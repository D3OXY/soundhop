import CoreAudio
import Foundation
import OSLog

// The driver exposes an input for other apps and a hidden mono output for us.
// Never change the user's default input or route speech to the main speakers.
final class Microphone {
  private var device: AudioObjectID = 0
  private var proc: AudioDeviceIOProcID?

  private static func lookup(_ name: String) -> AudioObjectID {
    var uid = name as CFString
    var key = address(kAudioHardwarePropertyTranslateUIDToDevice)
    var id: AudioObjectID = 0
    var size = UInt32(MemoryLayout.size(ofValue: id))
    let length = UInt32(MemoryLayout.size(ofValue: uid))
    let status = withUnsafePointer(to: &uid) { pointer in
      AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject), &key, length, pointer, &size, &id)
    }
    return status == noErr ? id : 0
  }

  static var input: AudioObjectID { lookup("dev.d3oxy.Soundhop.Microphone") }
  static var feed: AudioObjectID { lookup("dev.d3oxy.Soundhop.Feed") }

  static func inUse(_ id: AudioObjectID) -> Bool {
    var key = address(kAudioDevicePropertyDeviceIsRunningSomewhere)
    var running: UInt32 = 0
    var size = UInt32(MemoryLayout.size(ofValue: running))
    return AudioObjectGetPropertyData(id, &key, 0, nil, &size, &running) == noErr && running != 0
  }

  func start(_ id: AudioObjectID) throws {
    device = id
    try check(
      AudioDeviceCreateIOProcIDWithBlock(&proc, id, nil) { _, _, _, output, _ in
        let buffers = UnsafeMutableAudioBufferListPointer(output)
        guard buffers.count == 1, buffers[0].mNumberChannels == 1,
          let samples = buffers[0].mData?.assumingMemoryBound(to: Float.self)
        else { return }
        sh_mic_render(samples, Int(buffers[0].mDataByteSize) / MemoryLayout<Float>.size)
      }, "Attach microphone feed")
    try check(AudioDeviceStart(id, proc), "Start microphone feed")
    sh_mic(true)
  }

  deinit {
    sh_mic(false)
    if let proc {
      AudioDeviceStop(device, proc)
      AudioDeviceDestroyIOProcID(device, proc)
    }
    let stats = sh_mic_take_stats()
    if stats.repairs > 0 || stats.underruns > 0 || stats.skipped > 0 {
      let log = Logger(subsystem: "dev.d3oxy.Soundhop", category: "Microphone")
      log.notice(
        "Mic stream — max arrival gap \(stats.maxGapMs) ms, repair requests \(stats.repairs), skipped packets \(stats.skipped), underruns \(stats.underruns)"
      )
    }
  }
}
