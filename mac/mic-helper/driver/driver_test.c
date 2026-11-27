// SPDX-License-Identifier: AGPL-3.0-or-later
// Tests the built driver without installing it: loads the bundle's binary, reads every property the way the HAL
// does, and runs IO cycles to check that what goes into the feed comes out of the microphone.
//   driver_test <path to RemoteMic.driver/Contents/MacOS/RemoteMic>

#include <CoreAudio/AudioServerPlugIn.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int failures = 0;
static _Atomic int listChanges = 0;

static OSStatus PropertiesChanged(AudioServerPlugInHostRef host, AudioObjectID object, UInt32 count,
                                  const AudioObjectPropertyAddress* addresses) {
    (void)host;
    for (UInt32 i = 0; i < count; i++) {
        if (object == 1 && addresses[i].mSelector == kAudioPlugInPropertyDeviceList) listChanges++;
    }
    return 0;
}
#define CHECK(cond, ...)                              \
    do {                                              \
        if (!(cond)) {                                \
            failures++;                               \
            printf("FAIL line %d: ", __LINE__);       \
            printf(__VA_ARGS__);                      \
            printf("\n");                             \
        }                                             \
    } while (0)

static AudioServerPlugInDriverRef drv;

static AudioObjectPropertyAddress Addr(AudioObjectPropertySelector s, AudioObjectPropertyScope scope) {
    AudioObjectPropertyAddress a = {s, scope, kAudioObjectPropertyElementMain};
    return a;
}

static UInt32 GetU32(AudioObjectID obj, AudioObjectPropertySelector s, AudioObjectPropertyScope scope) {
    AudioObjectPropertyAddress a = Addr(s, scope);
    UInt32 v = 0xdeadbeef, n = 0;
    OSStatus e = (*drv)->GetPropertyData(drv, obj, 0, &a, 0, NULL, sizeof(v), &n, &v);
    CHECK(e == 0 && n == sizeof(v), "object %u property %.4s: error %d", obj, (char*)&s, (int)e);
    return v;
}

static void CheckString(AudioObjectID obj, AudioObjectPropertySelector s, const char* want) {
    AudioObjectPropertyAddress a = Addr(s, kAudioObjectPropertyScopeGlobal);
    CFStringRef v = NULL;
    UInt32 n = 0;
    OSStatus e = (*drv)->GetPropertyData(drv, obj, 0, &a, 0, NULL, sizeof(v), &n, &v);
    CHECK(e == 0 && v != NULL, "object %u string %.4s: error %d", obj, (char*)&s, (int)e);
    if (v == NULL) return;
    char buf[128] = {0};
    CFStringGetCString(v, buf, sizeof(buf), kCFStringEncodingUTF8);
    CHECK(strcmp(buf, want) == 0, "object %u: \"%s\", want \"%s\"", obj, buf, want);
    CFRelease(v);
}

// Every property listed here exists, and its data has the announced size.
static void CheckObject(AudioObjectID obj, const AudioObjectPropertySelector* list, int count) {
    AudioObjectPropertyScope scopes[] = {kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
                                         kAudioObjectPropertyScopeOutput};
    for (int i = 0; i < count; i++) {
        for (int s = 0; s < 3; s++) {
            AudioObjectPropertyAddress a = Addr(list[i], scopes[s]);
            CHECK((*drv)->HasProperty(drv, obj, 0, &a), "object %u lacks %.4s", obj, (const char*)&list[i]);
            UInt32 size = 999, n = 999;
            unsigned char data[256];
            OSStatus e = (*drv)->GetPropertyDataSize(drv, obj, 0, &a, 0, NULL, &size);
            CHECK(e == 0 && size <= sizeof(data), "object %u size of %.4s: %d", obj, (const char*)&list[i], (int)e);
            // TranslateUIDToDevice needs a qualifier; tested on its own.
            if (list[i] == kAudioPlugInPropertyTranslateUIDToDevice) continue;
            e = (*drv)->GetPropertyData(drv, obj, 0, &a, 0, NULL, sizeof(data), &n, data);
            CHECK(e == 0 && n == size, "object %u data of %.4s: error %d, %u of %u bytes", obj,
                  (const char*)&list[i], (int)e, n, size);
        }
    }
}

static UInt32 DeviceCount(void) {
    AudioObjectPropertyAddress a = Addr(kAudioPlugInPropertyDeviceList, kAudioObjectPropertyScopeGlobal);
    UInt32 size = 0;
    (*drv)->GetPropertyDataSize(drv, 1, 0, &a, 0, NULL, &size);
    return size / sizeof(AudioObjectID);
}

static AudioObjectID FindUID(CFStringRef uid) {
    AudioObjectPropertyAddress a = Addr(kAudioPlugInPropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal);
    AudioObjectID id = 99;
    UInt32 n = 0;
    (*drv)->GetPropertyData(drv, 1, 0, &a, sizeof(uid), &uid, sizeof(id), &n, &id);
    return id;
}

static void Run(AudioObjectID dev, UInt32 op, Float64 at, Float32* buf, UInt32 frames) {
    AudioServerPlugInIOCycleInfo c;
    memset(&c, 0, sizeof(c));
    c.mInputTime.mSampleTime = at;
    c.mOutputTime.mSampleTime = at;
    AudioObjectID stream = dev == 2 ? 3 : 5;
    CHECK((*drv)->DoIOOperation(drv, dev, stream, 1, op, frames, &c, buf, NULL) == 0, "IO operation");
}

int main(int argc, char** argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: driver_test <driver binary>\n");
        return 2;
    }
    void* lib = dlopen(argv[1], RTLD_NOW);
    if (!lib) {
        fprintf(stderr, "%s\n", dlerror());
        return 1;
    }
    void* (*create)(CFAllocatorRef, CFUUIDRef) = (void* (*)(CFAllocatorRef, CFUUIDRef))dlsym(lib, "RemoteMic_Create");
    CHECK(create != NULL, "no factory");
    if (!create) return 1;
    CHECK(create(NULL, IUnknownUUID) == NULL, "the factory answers only the plug-in type");
    void* obj = create(NULL, kAudioServerPlugInTypeUUID);
    CHECK(obj != NULL, "factory gave nothing");
    if (!obj) return 1;
    AudioServerPlugInDriverRef first = (AudioServerPlugInDriverRef)obj;
    LPVOID iface = NULL;
    CHECK((*first)->QueryInterface(first, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), &iface) == 0,
          "QueryInterface");
    drv = (AudioServerPlugInDriverRef)iface;
    static AudioServerPlugInHostInterface host = {.PropertiesChanged = PropertiesChanged};
    CHECK((*drv)->Initialize(drv, &host) == 0, "Initialize");

    const AudioObjectPropertySelector plugin[] = {
        kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner,
        kAudioObjectPropertyManufacturer, kAudioObjectPropertyOwnedObjects, kAudioPlugInPropertyDeviceList,
        kAudioPlugInPropertyBoxList, kAudioPlugInPropertyTranslateUIDToBox,
        kAudioPlugInPropertyTranslateUIDToDevice, kAudioPlugInPropertyResourceBundle};
    const AudioObjectPropertySelector device[] = {
        kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner,
        kAudioObjectPropertyName, kAudioObjectPropertyManufacturer, kAudioObjectPropertyOwnedObjects,
        kAudioDevicePropertyDeviceUID, kAudioDevicePropertyModelUID, kAudioDevicePropertyTransportType,
        kAudioDevicePropertyRelatedDevices, kAudioDevicePropertyClockDomain, kAudioDevicePropertyDeviceIsAlive,
        kAudioDevicePropertyDeviceIsRunning, kAudioDevicePropertyDeviceCanBeDefaultDevice,
        kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, kAudioDevicePropertyLatency,
        kAudioDevicePropertyStreams, kAudioObjectPropertyControlList, kAudioDevicePropertySafetyOffset,
        kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyAvailableNominalSampleRates,
        kAudioDevicePropertyIsHidden, kAudioDevicePropertyZeroTimeStampPeriod,
        kAudioDevicePropertyPreferredChannelsForStereo, kAudioDevicePropertyPreferredChannelLayout};
    const AudioObjectPropertySelector stream[] = {
        kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner,
        kAudioObjectPropertyOwnedObjects, kAudioStreamPropertyIsActive, kAudioStreamPropertyDirection,
        kAudioStreamPropertyTerminalType, kAudioStreamPropertyStartingChannel, kAudioStreamPropertyLatency,
        kAudioStreamPropertyVirtualFormat, kAudioStreamPropertyPhysicalFormat,
        kAudioStreamPropertyAvailableVirtualFormats, kAudioStreamPropertyAvailablePhysicalFormats};
#define COUNT(x) (int)(sizeof(x) / sizeof(x[0]))
    CheckObject(1, plugin, COUNT(plugin));
    CheckObject(2, device, COUNT(device));
    CheckObject(4, device, COUNT(device));
    CheckObject(3, stream, COUNT(stream));
    CheckObject(5, stream, COUNT(stream));

    CheckString(2, kAudioObjectPropertyName, "Remote Microphone");
    CheckString(2, kAudioDevicePropertyDeviceUID, "RemoteMic:Mic");
    CheckString(4, kAudioDevicePropertyDeviceUID, "RemoteMic:Feed");
    CHECK(GetU32(2, kAudioDevicePropertyIsHidden, kAudioObjectPropertyScopeGlobal) == 0, "mic hidden");
    CHECK(GetU32(4, kAudioDevicePropertyIsHidden, kAudioObjectPropertyScopeGlobal) == 1, "feed visible");
    CHECK(GetU32(2, kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioObjectPropertyScopeInput) == 1, "default in");
    CHECK(GetU32(4, kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioObjectPropertyScopeOutput) == 0, "default out");

    // The mic has one input stream and no output stream; the feed the other way round.
    for (int dev = 2; dev <= 4; dev += 2) {
        for (int in = 0; in <= 1; in++) {
            AudioObjectPropertyAddress a = Addr(kAudioDevicePropertyStreams,
                                                in ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput);
            UInt32 size = 0;
            (*drv)->GetPropertyDataSize(drv, dev, 0, &a, 0, NULL, &size);
            CHECK(size == ((dev == 2) == (in == 1) ? 4u : 0u), "streams of %d, input %d: %u bytes", dev, in, size);
        }
    }
    // Without a connected helper there is no microphone, only the hidden feed.
    CHECK(DeviceCount() == 1, "microphone listed before the feed runs");
    CHECK(FindUID(CFSTR("RemoteMic:Mic")) == 0, "microphone found before the feed runs");
    // A UID finds its device.
    {
        AudioObjectPropertyAddress a = Addr(kAudioPlugInPropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal);
        CFStringRef uid = CFSTR("RemoteMic:Feed");
        AudioObjectID id = 0;
        UInt32 n = 0;
        CHECK((*drv)->GetPropertyData(drv, 1, 0, &a, sizeof(uid), &uid, sizeof(id), &n, &id) == 0 && id == 4,
              "UID to device: %u", id);
    }
    // A string property with a short buffer is refused.
    {
        AudioObjectPropertyAddress a = Addr(kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal);
        UInt32 small = 0, n = 0;
        CHECK((*drv)->GetPropertyData(drv, 2, 0, &a, 0, NULL, sizeof(small), &n, &small) ==
              kAudioHardwareBadPropertySizeError, "short buffer");
    }
    // Only 48 kHz.
    {
        AudioObjectPropertyAddress a = Addr(kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal);
        Float64 rate = 48000;
        CHECK((*drv)->SetPropertyData(drv, 2, 0, &a, 0, NULL, sizeof(rate), &rate) == 0, "48 kHz refused");
        rate = 44100;
        CHECK((*drv)->SetPropertyData(drv, 2, 0, &a, 0, NULL, sizeof(rate), &rate) != 0, "44.1 kHz accepted");
    }

    // IO: both devices run; the feed writes ahead, the mic reads the same sample times.
    CHECK((*drv)->StartIO(drv, 4, 2) == 0, "start feed");
    usleep(100000);
    CHECK(listChanges == 1 && DeviceCount() == 2 && FindUID(CFSTR("RemoteMic:Mic")) == 2,
          "the microphone appears: %d changes, %u devices", (int)listChanges, DeviceCount());
    CHECK((*drv)->StartIO(drv, 2, 1) == 0, "start mic");
    CHECK(GetU32(2, kAudioDevicePropertyDeviceIsRunning, kAudioObjectPropertyScopeGlobal) == 1, "mic running");
    Float64 t1 = -1, t2 = -1;
    UInt64 h1 = 0, h2 = 0, s1 = 0, s2 = 0;
    (*drv)->GetZeroTimeStamp(drv, 2, 1, &t1, &h1, &s1);
    (*drv)->GetZeroTimeStamp(drv, 4, 2, &t2, &h2, &s2);
    CHECK(t1 == t2 && h1 == h2 && s1 == s2, "the devices share one clock");

    Float32 out[512], in[512];
    for (int i = 0; i < 512; i++) out[i] = (Float32)(i + 1) / 1000.0f;
    Run(2, kAudioServerPlugInIOOperationReadInput, 1000, in, 512);
    for (int i = 0; i < 512; i++) CHECK(in[i] == 0, "nothing written yet: silence");
    Run(4, kAudioServerPlugInIOOperationWriteMix, 1000, out, 512);
    Run(2, kAudioServerPlugInIOOperationReadInput, 1000, in, 512);
    CHECK(memcmp(in, out, sizeof(out)) == 0, "the mic reads what the feed wrote");
    Run(2, kAudioServerPlugInIOOperationReadInput, 1256, in, 512);
    CHECK(in[0] == out[256] && in[255] == out[511] && in[256] == 0 && in[511] == 0, "past the end: silence");
    Run(2, kAudioServerPlugInIOOperationReadInput, 744, in, 512);
    CHECK(in[0] == 0 && in[255] == 0 && in[256] == out[0], "before the start: silence");
    // A gap in the writes is silence, also over old ring content.
    Run(4, kAudioServerPlugInIOOperationWriteMix, 2000, out, 512);
    Run(2, kAudioServerPlugInIOOperationReadInput, 1512, in, 512);
    for (int i = 0; i < 488; i++) CHECK(in[i] == 0, "gap at %d", i);
    CHECK(in[488] == out[0], "after the gap");
    // One ring later the same places are read as silence, not as the old samples.
    Run(2, kAudioServerPlugInIOOperationReadInput, 2000 + 65536, in, 512);
    for (int i = 0; i < 512; i++) CHECK(in[i] == 0, "old audio repeated");
    // A write far ahead (more than the ring) restarts the valid range.
    Run(4, kAudioServerPlugInIOOperationWriteMix, 500000, out, 512);
    Run(2, kAudioServerPlugInIOOperationReadInput, 499744, in, 512);
    CHECK(in[0] == 0 && in[255] == 0 && in[256] == out[0], "after a jump");
    // After both stop, the microphone goes, the clock restarts and nothing old is left.
    CHECK((*drv)->StopIO(drv, 2, 1) == 0 && (*drv)->StopIO(drv, 4, 2) == 0, "stop");
    usleep(100000);
    CHECK(listChanges == 2 && DeviceCount() == 1, "the microphone goes: %d changes", (int)listChanges);
    CHECK((*drv)->StartIO(drv, 4, 2) == 0 && (*drv)->StartIO(drv, 2, 1) == 0, "start again");
    (*drv)->GetZeroTimeStamp(drv, 2, 1, &t2, &h2, &s2);
    CHECK(s2 != s1, "new clock seed");
    Run(2, kAudioServerPlugInIOOperationReadInput, 500000, in, 512);
    for (int i = 0; i < 512; i++) CHECK(in[i] == 0, "old audio after a restart");
    (*drv)->StopIO(drv, 2, 1);
    (*drv)->StopIO(drv, 4, 2);

    printf(failures ? "driver_test: %d failures\n" : "driver_test: ok\n", failures);
    return failures != 0;
}
