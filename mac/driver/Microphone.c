// Core Audio owns both clocks and calls WriteMix and ReadInput on separate IO threads.
// Only the microphone appears in the device picker. Soundhop opens the feed by UID.
#include <CoreAudio/AudioServerPlugIn.h>
#include <mach/mach_time.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <string.h>

typedef AudioServerPlugInDriverRef Driver;
typedef const AudioObjectPropertyAddress *Address;
typedef const AudioServerPlugInIOCycleInfo *Cycle;
enum { Plugin = kAudioObjectPlugInObject, Mic, Feed, MicStream, FeedStream };
enum { Rate = 48000, Period = 16384, Capacity = 8192 };
#define MicUID CFSTR("dev.d3oxy.Soundhop.Microphone")
#define FeedUID CFSTR("dev.d3oxy.Soundhop.Feed")
static const AudioStreamBasicDescription format = {
    .mSampleRate = Rate,
    .mFormatID = kAudioFormatLinearPCM,
    .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
    .mBytesPerPacket = 4,
    .mFramesPerPacket = 1,
    .mBytesPerFrame = 4,
    .mChannelsPerFrame = 1,
    .mBitsPerChannel = 32,
};

static AudioServerPlugInDriverInterface interface;
static AudioServerPlugInDriverInterface *driver = &interface;
static atomic_uint refs = 1;

void *SoundhopFactory(CFAllocatorRef allocator, CFUUIDRef type) {
    return CFEqual(type, kAudioServerPlugInTypeUUID) ? &driver : NULL;
}
static ULONG retain(void *self) { return ++refs; }
static ULONG release(void *self) { return --refs; }
static HRESULT query(void *self, REFIID uuid, void **out) {
    if (!out)
        return E_POINTER;
    CFUUIDRef id = CFUUIDCreateFromUUIDBytes(NULL, uuid);
    bool matches = CFEqual(id, IUnknownUUID) || CFEqual(id, kAudioServerPlugInDriverInterfaceUUID);
    CFRelease(id);
    *out = matches ? &driver : NULL;
    if (!matches)
        return E_NOINTERFACE;
    retain(self);
    return S_OK;
}

static Float64 ticksPerPeriod;
static UInt64 epoch;
static atomic_uint running[Feed + 1];

static OSStatus initialize(Driver d, AudioServerPlugInHostRef host) {
    mach_timebase_info_data_t timebase;
    mach_timebase_info(&timebase);
    ticksPerPeriod = 1e9 * Period * timebase.denom / (Rate * (double)timebase.numer);
    epoch = mach_absolute_time();
    return noErr;
}
static OSStatus create(Driver d, CFDictionaryRef desc, const AudioServerPlugInClientInfo *client,
                       AudioObjectID *out) {
    return kAudioHardwareUnsupportedOperationError;
}
static OSStatus destroy(Driver d, AudioObjectID id) {
    return kAudioHardwareUnsupportedOperationError;
}
static OSStatus client(Driver d, AudioObjectID id, const AudioServerPlugInClientInfo *info) {
    return id == Mic || id == Feed ? noErr : kAudioHardwareBadDeviceError;
}
static OSStatus configure(Driver d, AudioObjectID id, UInt64 action, void *info) {
    return kAudioHardwareUnsupportedOperationError;
}

// A single description supplies HasProperty, GetPropertyDataSize and GetPropertyData.
typedef union {
    UInt32 number;
    AudioObjectID devices[2];
    Float64 rate;
    AudioValueRange range;
    CFStringRef string;
    AudioStreamBasicDescription format;
    AudioStreamRangedDescription ranged;
} Value;

static int property(AudioObjectID id, Address a, UInt32 qsize, const void *qualifier, Value *v) {
    if (id < Plugin || id > FeedStream || !a || a->mElement != kAudioObjectPropertyElementMain)
        return -1;
    bool input = id == Mic || id == MicStream;
    bool stream = id == MicStream || id == FeedStream;
    bool scoped =
        a->mScope == kAudioObjectPropertyScopeGlobal ||
        a->mScope == (input ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput);
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass:
        v->number = kAudioObjectClassID;
        break;
    case kAudioObjectPropertyClass:
        v->number = id == Plugin ? kAudioPlugInClassID
                    : stream     ? kAudioStreamClassID
                                 : kAudioDeviceClassID;
        break;
    case kAudioObjectPropertyOwner:
        v->number = id == Plugin ? kAudioObjectUnknown : stream ? id - 2 : Plugin;
        break;
    case kAudioObjectPropertyManufacturer:
        v->string = CFSTR("Soundhop");
        return sizeof(v->string);
    case kAudioObjectPropertyName:
        v->string = id == Plugin ? CFSTR("Soundhop")
                    : input      ? CFSTR("Soundhop Microphone")
                                 : CFSTR("Soundhop Feed");
        return sizeof(v->string);
    case kAudioObjectPropertyOwnedObjects:
        if (id == Plugin) {
            v->devices[0] = Mic;
            v->devices[1] = Feed;
            return sizeof(v->devices);
        }
        if (stream || !scoped)
            return 0;
        v->number = id + 2;
        break;
    default:
        if (id == Plugin) {
            switch (a->mSelector) {
            case kAudioPlugInPropertyBundleID:
                v->string = MicUID;
                return sizeof(v->string);
            case kAudioPlugInPropertyResourceBundle:
                v->string = CFSTR("");
                return sizeof(v->string);
            case kAudioPlugInPropertyDeviceList:
                v->devices[0] = Mic;
                v->devices[1] = Feed;
                return sizeof(v->devices);
            case kAudioPlugInPropertyTranslateUIDToDevice: {
                CFStringRef uid = NULL;
                if (qualifier && qsize == sizeof(uid))
                    memcpy(&uid, qualifier, sizeof(uid));
                v->number = uid && CFEqual(uid, MicUID)    ? Mic
                            : uid && CFEqual(uid, FeedUID) ? Feed
                                                           : kAudioObjectUnknown;
                break;
            }
            case kAudioPlugInPropertyBoxList:
            case kAudioPlugInPropertyClockDeviceList:
                return 0;
            default:
                return -1;
            }
        } else if (stream) {
            switch (a->mSelector) {
            case kAudioStreamPropertyDirection:
                v->number = input;
                break;
            case kAudioStreamPropertyTerminalType:
                v->number =
                    input ? kAudioStreamTerminalTypeMicrophone : kAudioStreamTerminalTypeLine;
                break;
            case kAudioStreamPropertyIsActive:
            case kAudioStreamPropertyStartingChannel:
                v->number = 1;
                break;
            case kAudioStreamPropertyLatency:
                v->number = 0;
                break;
            case kAudioStreamPropertyPhysicalFormat:
            case kAudioStreamPropertyVirtualFormat:
                v->format = format;
                return sizeof(v->format);
            case kAudioStreamPropertyAvailablePhysicalFormats:
            case kAudioStreamPropertyAvailableVirtualFormats:
                v->ranged = (AudioStreamRangedDescription){format, {Rate, Rate}};
                return sizeof(v->ranged);
            default:
                return -1;
            }
        } else {
            switch (a->mSelector) {
            case kAudioDevicePropertyDeviceUID:
            case kAudioDevicePropertyModelUID:
                v->string = input ? MicUID : FeedUID;
                return sizeof(v->string);
            case kAudioDevicePropertyTransportType:
                v->number = kAudioDeviceTransportTypeVirtual;
                break;
            case kAudioDevicePropertyRelatedDevices:
                v->number = id;
                break;
            case kAudioDevicePropertyDeviceIsAlive:
                v->number = 1;
                break;
            case kAudioDevicePropertyDeviceIsRunning:
                v->number = running[id] != 0;
                break;
            case kAudioDevicePropertyDeviceCanBeDefaultDevice:
                v->number = input && scoped;
                break;
            case kAudioDevicePropertyIsHidden:
                v->number = !input;
                break;
            case kAudioDevicePropertyClockDomain:
            case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
            case kAudioDevicePropertyLatency:
            case kAudioDevicePropertySafetyOffset:
                v->number = 0;
                break;
            case kAudioDevicePropertyStreams:
                if (!scoped)
                    return 0;
                v->number = id + 2;
                break;
            case kAudioObjectPropertyControlList:
                return 0;
            case kAudioDevicePropertyNominalSampleRate:
                v->rate = Rate;
                return sizeof(v->rate);
            case kAudioDevicePropertyAvailableNominalSampleRates:
                v->range = (AudioValueRange){Rate, Rate};
                return sizeof(v->range);
            case kAudioDevicePropertyZeroTimeStampPeriod:
                v->number = Period;
                break;
            case kAudioDevicePropertyClockAlgorithm:
                v->number = kAudioDeviceClockAlgorithmRaw;
                break;
            default:
                return -1;
            }
        }
    }
    return sizeof(v->number);
}

static Boolean has(Driver d, AudioObjectID id, pid_t pid, Address a) {
    Value v;
    return property(id, a, 0, NULL, &v) >= 0;
}
static OSStatus settable(Driver d, AudioObjectID id, pid_t pid, Address a, Boolean *out) {
    *out = false;
    return has(d, id, pid, a) ? noErr : kAudioHardwareUnknownPropertyError;
}
static OSStatus size(Driver d, AudioObjectID id, pid_t pid, Address a, UInt32 n, const void *q,
                     UInt32 *out) {
    Value v;
    int bytes = property(id, a, n, q, &v);
    if (bytes < 0)
        return kAudioHardwareUnknownPropertyError;
    *out = bytes;
    return noErr;
}
static OSStatus get(Driver d, AudioObjectID id, pid_t pid, Address a, UInt32 n, const void *q,
                    UInt32 capacity, UInt32 *written, void *out) {
    Value v = {0};
    int bytes = property(id, a, n, q, &v);
    if (bytes < 0)
        return kAudioHardwareUnknownPropertyError;
    if ((UInt32)bytes > capacity) {
        if (a->mSelector != kAudioObjectPropertyOwnedObjects &&
            a->mSelector != kAudioPlugInPropertyDeviceList &&
            a->mSelector != kAudioDevicePropertyStreams)
            return kAudioHardwareBadPropertySizeError;
        bytes = capacity / sizeof(AudioObjectID) * sizeof(AudioObjectID);
    }
    if (bytes)
        memcpy(out, &v, bytes);
    *written = bytes;
    return noErr;
}
static OSStatus set(Driver d, AudioObjectID id, pid_t pid, Address a, UInt32 n, const void *q,
                    UInt32 bytes, const void *data) {
    return kAudioHardwareIllegalOperationError;
}

// Single producer and consumer. Publish samples only after copying. A restart on
// either side discards queued speech, and a short read is padded with silence.
static float ring[Capacity];
static atomic_uint_fast64_t head, tail, discardBefore;
static OSStatus start(Driver d, AudioObjectID id, UInt32 clientID) {
    if (id != Mic && id != Feed)
        return kAudioHardwareBadDeviceError;
    if (atomic_fetch_add(&running[id], 1) == 0)
        discardBefore = atomic_load(&head);
    return noErr;
}
static OSStatus stop(Driver d, AudioObjectID id, UInt32 clientID) {
    if (id != Mic && id != Feed)
        return kAudioHardwareBadDeviceError;
    if (running[id])
        --running[id];
    return noErr;
}
static OSStatus timestamp(Driver d, AudioObjectID id, UInt32 clientID, Float64 *sample,
                          UInt64 *host, UInt64 *seed) {
    UInt64 periods = (mach_absolute_time() - epoch) / ticksPerPeriod;
    *sample = periods * Period;
    *host = epoch + (UInt64)(periods * ticksPerPeriod);
    *seed = 1;
    return noErr;
}
static Boolean supported(AudioObjectID id, UInt32 op) {
    return (id == Mic && op == kAudioServerPlugInIOOperationReadInput) ||
           (id == Feed && op == kAudioServerPlugInIOOperationWriteMix);
}
static OSStatus willDo(Driver d, AudioObjectID id, UInt32 clientID, UInt32 op, Boolean *will,
                       Boolean *inPlace) {
    *will = supported(id, op);
    *inPlace = true;
    return noErr;
}
static OSStatus boundary(Driver d, AudioObjectID id, UInt32 clientID, UInt32 op, UInt32 count,
                         Cycle cycle) {
    return noErr;
}
static OSStatus process(Driver d, AudioObjectID id, AudioObjectID stream, UInt32 clientID,
                        UInt32 op, UInt32 count, Cycle cycle, void *main, void *secondary) {
    if (!supported(id, op) || !main || stream != id + 2)
        return kAudioHardwareIllegalOperationError;
    float *samples = main;
    UInt64 r = tail;
    UInt64 w = head;
    if (id == Feed) {
        if (!running[Mic] || count > Capacity - (w - r))
            return noErr;
        for (UInt32 i = 0; i < count; ++i)
            ring[(w + i) % Capacity] = samples[i];
        head = w + count;
    } else {
        UInt64 floor = discardBefore;
        if (r < floor)
            r = floor;
        if (!running[Feed] || r > w)
            r = w;
        UInt32 available = w - r < count ? (UInt32)(w - r) : count;
        for (UInt32 i = 0; i < available; ++i)
            samples[i] = ring[(r + i) % Capacity];
        memset(samples + available, 0, (count - available) * sizeof(float));
        tail = r + available;
    }
    return noErr;
}

static AudioServerPlugInDriverInterface interface = {
    .QueryInterface = query,
    .AddRef = retain,
    .Release = release,
    .Initialize = initialize,
    .CreateDevice = create,
    .DestroyDevice = destroy,
    .AddDeviceClient = client,
    .RemoveDeviceClient = client,
    .PerformDeviceConfigurationChange = configure,
    .AbortDeviceConfigurationChange = configure,
    .HasProperty = has,
    .IsPropertySettable = settable,
    .GetPropertyDataSize = size,
    .GetPropertyData = get,
    .SetPropertyData = set,
    .StartIO = start,
    .StopIO = stop,
    .GetZeroTimeStamp = timestamp,
    .WillDoIOOperation = willDo,
    .BeginIOOperation = boundary,
    .DoIOOperation = process,
    .EndIOOperation = boundary,
};
