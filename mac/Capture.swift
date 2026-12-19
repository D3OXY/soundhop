import CoreAudio
import Foundation

struct AudioError: Error, CustomStringConvertible {
  let description: String
  init(_ text: String) { description = text }
}

func check(_ status: OSStatus, _ operation: String) throws {
  guard status == noErr else { throw AudioError("\(operation) (\(status))") }
}

func address(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
  AudioObjectPropertyAddress(
    mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
    mElement: kAudioObjectPropertyElementMain)
}

final class Capture {
  private var description = CATapDescription(stereoGlobalTapButExcludeProcesses: [])
  private var tap: AudioObjectID = 0
  private var device: AudioObjectID = 0
  private var activity: NSObjectProtocol?
  private var proc: AudioDeviceIOProcID?
  private var output: AudioObjectID = 0
  private var rate: UInt32 = 0
  private(set) var muted = false

  private static func defaultOutput() -> AudioObjectID {
    var value: AudioObjectID = 0
    var size = UInt32(MemoryLayout.size(ofValue: value))
    var key = address(kAudioHardwarePropertyDefaultOutputDevice)
    _ = AudioObjectGetPropertyData(
      AudioObjectID(kAudioObjectSystemObject), &key, 0, nil, &size, &value)
    return value
  }

  private func sampleRate() throws -> UInt32 {
    var key = address(kAudioTapPropertyFormat)
    var format = AudioStreamBasicDescription()
    var size = UInt32(MemoryLayout.size(ofValue: format))
    try check(AudioObjectGetPropertyData(tap, &key, 0, nil, &size, &format), "Read tap format")
    guard format.mFormatID == kAudioFormatLinearPCM,
      format.mFormatFlags & kAudioFormatFlagIsFloat != 0,
      format.mBitsPerChannel == 32, format.mChannelsPerFrame == 2,
      (8000...384000).contains(format.mSampleRate)
    else { throw AudioError("Unsupported system audio format") }
    return UInt32(format.mSampleRate.rounded())
  }

  var needsRestart: Bool { output != Self.defaultOutput() || (try? sampleRate()) != rate }

  func start(excludingSelf: Bool) throws {
    if excludingSelf {
      // The hidden output carries speech. Never include it in the global tap.
      var key = address(kAudioHardwarePropertyTranslatePIDToProcessObject)
      var pid = getpid()
      var process: AudioObjectID = 0
      var size = UInt32(MemoryLayout.size(ofValue: process))
      try check(
        AudioObjectGetPropertyData(
          AudioObjectID(kAudioObjectSystemObject), &key, UInt32(MemoryLayout<pid_t>.size),
          &pid, &size, &process), "Identify microphone feed")
      guard process != 0 else { throw AudioError("Couldn’t exclude microphone feed") }
      description = CATapDescription(stereoGlobalTapButExcludeProcesses: [process])
    }
    output = Self.defaultOutput()
    description.name = "Soundhop Stereo"
    description.uuid = UUID()
    description.isPrivate = true
    description.muteBehavior = .unmuted
    try check(AudioHardwareCreateProcessTap(description, &tap), "Create system audio tap")
    rate = try sampleRate()
    let config: [String: Any] = [
      kAudioAggregateDeviceNameKey: "Soundhop Capture",
      kAudioAggregateDeviceUIDKey: UUID().uuidString,
      kAudioAggregateDeviceIsPrivateKey: true,
      kAudioAggregateDeviceTapAutoStartKey: true,
      kAudioAggregateDeviceTapListKey: [
        [
          kAudioSubTapUIDKey: description.uuid.uuidString,
          kAudioSubTapDriftCompensationKey: true,
        ]
      ],
    ]
    try check(
      AudioHardwareCreateAggregateDevice(config as CFDictionary, &device), "Create capture device")
    let hz = rate
    try check(
      AudioDeviceCreateIOProcIDWithBlock(&proc, device, nil) { _, input, _, _, _ in
        let buffers = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: input))
        guard !buffers.isEmpty, let left = buffers[0].mData?.assumingMemoryBound(to: Float.self)
        else { return }
        if buffers.count == 1, buffers[0].mNumberChannels == 2 {
          sh_submit(left, nil, Int(buffers[0].mDataByteSize) / 8, hz)
        } else if buffers.count == 2, buffers[0].mNumberChannels == 1,
          buffers[1].mNumberChannels == 1,
          let right = buffers[1].mData?.assumingMemoryBound(to: Float.self)
        {
          sh_submit(
            left, right, Int(min(buffers[0].mDataByteSize, buffers[1].mDataByteSize)) / 4, hz)
        }
      }, "Attach capture callback")
    try check(AudioDeviceStart(device, proc), "Start capture")
    setActive(true)
  }

  func setActive(_ active: Bool) {
    guard active != (activity != nil) else { return }
    if let activity {
      ProcessInfo.processInfo.endActivity(activity)
      self.activity = nil
      return
    }
    activity = ProcessInfo.processInfo.beginActivity(
      options: .userInitiatedAllowingIdleSystemSleep, reason: "Streaming system audio to Windows")
  }

  func setMuted(_ value: Bool) throws {
    guard muted != value else { return }
    description.muteBehavior = value ? .mutedWhenTapped : .unmuted
    var key = address(kAudioTapPropertyDescription)
    var pointer = Unmanaged.passUnretained(description).toOpaque()
    let size = UInt32(MemoryLayout.size(ofValue: pointer))
    try check(
      AudioObjectSetPropertyData(tap, &key, 0, nil, size, &pointer), "Change local playback")
    muted = value
  }

  deinit {
    if let activity { ProcessInfo.processInfo.endActivity(activity) }
    if let proc {
      AudioDeviceStop(device, proc)
      AudioDeviceDestroyIOProcID(device, proc)
    }
    if device != 0 { AudioHardwareDestroyAggregateDevice(device) }
    if tap != 0 { AudioHardwareDestroyProcessTap(tap) }
  }
}
