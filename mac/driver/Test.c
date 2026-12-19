// Load the packaged factory in this process. No HAL installation or live devices.
#include <CoreAudio/AudioServerPlugIn.h>
#include <assert.h>
#include <string.h>

static AudioServerPlugInDriverRef driver;

static UInt32 readID(AudioObjectID id, UInt32 selector, UInt32 scope, CFStringRef uid) {
    AudioObjectPropertyAddress address = {selector, scope, kAudioObjectPropertyElementMain};
    UInt32 value = 0, size = 0;
    assert((*driver)->HasProperty(driver, id, 0, &address));
    assert(!(*driver)->GetPropertyData(driver, id, 0, &address, uid ? sizeof(uid) : 0,
                                       uid ? &uid : NULL, sizeof(value), &size, &value));
    assert(size == sizeof(value));
    return value;
}

int main(int argc, char **argv) {
    assert(argc == 2);
    CFURLRef url =
        CFURLCreateFromFileSystemRepresentation(NULL, (UInt8 *)argv[1], strlen(argv[1]), true);
    CFPlugInRef plugin = CFPlugInCreate(NULL, url);
    assert(plugin);
    CFArrayRef ids = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    assert(ids && CFArrayGetCount(ids) == 1);
    AudioServerPlugInDriverRef factory =
        CFPlugInInstanceCreate(NULL, CFArrayGetValueAtIndex(ids, 0), kAudioServerPlugInTypeUUID);
    assert(factory);
    assert(!(*factory)->QueryInterface(
        factory, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), (void **)&driver));
    AudioServerPlugInHostInterface host = {0};
    assert(!(*driver)->Initialize(driver, &host));

    UInt32 global = kAudioObjectPropertyScopeGlobal;
    UInt32 mic = readID(kAudioObjectPlugInObject, kAudioPlugInPropertyTranslateUIDToDevice, global,
                        CFSTR("dev.d3oxy.Soundhop.Microphone"));
    UInt32 feed = readID(kAudioObjectPlugInObject, kAudioPlugInPropertyTranslateUIDToDevice, global,
                         CFSTR("dev.d3oxy.Soundhop.Feed"));
    assert(mic && feed && mic != feed);
    assert(!readID(mic, kAudioDevicePropertyIsHidden, global, NULL));
    assert(readID(feed, kAudioDevicePropertyIsHidden, global, NULL));
    UInt32 input = readID(mic, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput, NULL);
    UInt32 output =
        readID(feed, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput, NULL);
    assert(!(*driver)->StartIO(driver, mic, 1));
    assert(!(*driver)->StartIO(driver, feed, 2));
    AudioServerPlugInIOCycleInfo cycle = {0};
    float data[240], out[256];
    for (int i = 0; i < 240; ++i)
        data[i] = (i - 120) / 128.f;
    for (int pass = 0; pass < 100; ++pass) {
        assert(!(*driver)->DoIOOperation(driver, feed, output, 2,
                                         kAudioServerPlugInIOOperationWriteMix, 240, &cycle, data,
                                         NULL));
        if (pass == 99) {
            assert(!(*driver)->StopIO(driver, feed, 2));
            assert(!(*driver)->StartIO(driver, feed, 2));
        }
        assert(!(*driver)->DoIOOperation(
            driver, mic, input, 1, kAudioServerPlugInIOOperationReadInput, 256, &cycle, out, NULL));
        for (int i = 0; i < 256; ++i)
            assert(out[i] == (i < 240 && pass != 99 ? data[i] : 0.f));
    }
    assert(!(*driver)->StopIO(driver, feed, 2));
    assert(!(*driver)->StopIO(driver, mic, 1));
    (*driver)->Release(driver);
    CFRelease(ids);
    CFRelease(plugin);
    CFRelease(url);
}
