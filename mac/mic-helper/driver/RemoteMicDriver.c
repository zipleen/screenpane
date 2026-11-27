// SPDX-License-Identifier: AGPL-3.0-or-later
// Remote Mic: an AudioServerPlugIn (HAL driver) with one virtual microphone, 48 kHz mono.
//
// The driver publishes two devices that share one clock and one ring buffer:
//  * "Remote Microphone": input only, visible. Call apps record from it.
//  * "Remote Microphone Feed": output only, hidden (found by its UID only). The helper app plays the network
//    audio into it.
// What is played into the feed at sample time T is read from the microphone at sample time T. Where nothing was
// played, the microphone reads silence. The microphone is there only while the feed plays (a device is connected).
// The driver does no networking and keeps nothing on disk.
//
// Written against <CoreAudio/AudioServerPlugIn.h> (Apple's NullAudio sample shows the same interface). ADR 0010.

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stddef.h>
#include <string.h>

#define PLUGIN_BUNDLE_ID "org.remotemic.driver"
#define SAMPLE_RATE 48000.0
#define ZERO_TS_PERIOD 16384u  // frames between zero time stamps
#define RING_FRAMES 65536u     // power of two, 1.36 s
#define SAFETY_OFFSET 48u      // frames
#define CLOCK_DOMAIN 0x524d4943u  // 'RMIC': both devices share one clock

enum {
    kObjPlugIn = kAudioObjectPlugInObject,
    kObjMicDevice = 2,
    kObjMicStream = 3,
    kObjFeedDevice = 4,
    kObjFeedStream = 5,
};

// ---------------------------------------------------------------------------------------------------------------
// State

static pthread_mutex_t gStateLock = PTHREAD_MUTEX_INITIALIZER;
static _Atomic ULONG gRefCount = 1;
static AudioServerPlugInHostRef gHost = NULL;

// IO: how many StartIO calls are open on each device.
static UInt32 gMicIOCount = 0;
static UInt32 gFeedIOCount = 0;
// The shared clock: sample time 0 is at gAnchorHostTime. gSeed changes when the clock restarts.
static _Atomic UInt64 gAnchorHostTime = 0;
static _Atomic UInt64 gSeed = 1;
static Float64 gHostTicksPerFrame = 0;

// The ring between the feed's output and the microphone's input, indexed by sample time.
static Float32 gRing[RING_FRAMES];
// Valid samples are in [gValidFrom, gWrittenEnd), at most the last RING_FRAMES of them.
static _Atomic UInt64 gValidFrom = 0;
static _Atomic UInt64 gWrittenEnd = 0;

// The microphone is in the device list while the feed runs.
static bool MicPresent(void) {
    pthread_mutex_lock(&gStateLock);
    bool present = gFeedIOCount > 0;
    pthread_mutex_unlock(&gStateLock);
    return present;
}

// Tells the host that the device list changed. Not from inside the IO call that changed it.
static void NotifyDeviceList(void) {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        if (gHost != NULL && gHost->PropertiesChanged != NULL) {
            AudioObjectPropertyAddress changed[] = {
                {kAudioPlugInPropertyDeviceList, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain},
                {kAudioObjectPropertyOwnedObjects, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain},
            };
            gHost->PropertiesChanged(gHost, kObjPlugIn, 2, changed);
        }
    });
}

// ---------------------------------------------------------------------------------------------------------------
// Ring

static void RingReset(void) {
    atomic_store(&gWrittenEnd, 0);
    atomic_store(&gValidFrom, 0);
    memset(gRing, 0, sizeof(gRing));
}

// Writes `frames` samples at sample time `at`. A gap since the last write becomes silence.
static void RingWrite(UInt64 at, const Float32* samples, UInt32 frames) {
    if (frames > RING_FRAMES) {
        return;
    }
    UInt64 end = atomic_load_explicit(&gWrittenEnd, memory_order_relaxed);
    if (end == 0 || at + RING_FRAMES <= end || at >= end + RING_FRAMES) {
        // First write, or the time line jumped: start again from here.
        atomic_store(&gWrittenEnd, 0);
        atomic_store(&gValidFrom, at);
    } else if (at > end) {
        for (UInt64 t = end; t < at; t++) {
            gRing[t % RING_FRAMES] = 0;
        }
    }
    for (UInt32 i = 0; i < frames; i++) {
        gRing[(at + i) % RING_FRAMES] = samples[i];
    }
    atomic_store_explicit(&gWrittenEnd, at + frames, memory_order_release);
}

// Reads `frames` samples at sample time `at`: silence where nothing (or no longer anything) was written.
static void RingRead(UInt64 at, Float32* out, UInt32 frames) {
    UInt64 end = atomic_load_explicit(&gWrittenEnd, memory_order_acquire);
    UInt64 from = atomic_load(&gValidFrom);
    for (UInt32 i = 0; i < frames; i++) {
        UInt64 t = at + i;
        bool valid = t >= from && t < end && t + RING_FRAMES > end;
        out[i] = valid ? gRing[t % RING_FRAMES] : 0;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Properties

static AudioStreamBasicDescription StreamFormat(void) {
    AudioStreamBasicDescription f = {0};
    f.mSampleRate = SAMPLE_RATE;
    f.mFormatID = kAudioFormatLinearPCM;
    f.mFormatFlags = kAudioFormatFlagsNativeFloatPacked;
    f.mBytesPerPacket = sizeof(Float32);
    f.mFramesPerPacket = 1;
    f.mBytesPerFrame = sizeof(Float32);
    f.mChannelsPerFrame = 1;
    f.mBitsPerChannel = 32;
    return f;
}

static bool IsDevice(AudioObjectID obj) { return obj == kObjMicDevice || obj == kObjFeedDevice; }
static bool IsStream(AudioObjectID obj) { return obj == kObjMicStream || obj == kObjFeedStream; }

// The answer to a property read. `size` is always set; `data` is filled only when `fill`.
typedef struct {
    UInt32 size;
    UInt32 itemSize;  // lists: size of one item (a shorter buffer gets whole items); 0: all or nothing
    _Alignas(8) unsigned char data[128];
} Answer;

#define ANSWER_VALUE(type, value)             \
    do {                                      \
        type v_ = (value);                    \
        a->size = sizeof(type);               \
        if (fill) memcpy(a->data, &v_, sizeof(type)); \
    } while (0)

// Strings are created only when filled: the caller releases them.
#define ANSWER_STRING(literal) ANSWER_VALUE(CFStringRef, CFStringCreateWithCString(NULL, literal, kCFStringEncodingUTF8))

static void AnswerIDs(Answer* a, const AudioObjectID* ids, UInt32 n) {
    a->itemSize = sizeof(AudioObjectID);
    a->size = n * sizeof(AudioObjectID);
    memcpy(a->data, ids, a->size);
}

static OSStatus PlugInProperty(const AudioObjectPropertyAddress* addr, UInt32 qualSize, const void* qual, bool fill,
                               Answer* a) {
    // The feed always; the microphone only while the feed runs.
    static const AudioObjectID devices[] = {kObjFeedDevice, kObjMicDevice};
    UInt32 count = MicPresent() ? 2 : 1;
    switch (addr->mSelector) {
        case kAudioObjectPropertyBaseClass: ANSWER_VALUE(AudioClassID, kAudioObjectClassID); break;
        case kAudioObjectPropertyClass: ANSWER_VALUE(AudioClassID, kAudioPlugInClassID); break;
        case kAudioObjectPropertyOwner: ANSWER_VALUE(AudioObjectID, kAudioObjectUnknown); break;
        case kAudioObjectPropertyManufacturer: ANSWER_STRING("Remote Mic"); break;
        case kAudioObjectPropertyOwnedObjects:
        case kAudioPlugInPropertyDeviceList: AnswerIDs(a, devices, count); break;
        case kAudioPlugInPropertyBoxList: AnswerIDs(a, devices, 0); break;
        case kAudioPlugInPropertyTranslateUIDToBox: ANSWER_VALUE(AudioObjectID, kAudioObjectUnknown); break;
        case kAudioPlugInPropertyTranslateUIDToDevice: {
            AudioObjectID found = kAudioObjectUnknown;
            if (fill) {
                if (qualSize != sizeof(CFStringRef) || qual == NULL) return kAudioHardwareBadPropertySizeError;
                CFStringRef uid = *(const CFStringRef*)qual;
                if (uid != NULL && CFStringCompare(uid, CFSTR("RemoteMic:Mic"), 0) == kCFCompareEqualTo &&
                    count == 2) {
                    found = kObjMicDevice;
                } else if (uid != NULL &&
                           CFStringCompare(uid, CFSTR("RemoteMic:Feed"), 0) == kCFCompareEqualTo) {
                    found = kObjFeedDevice;
                }
            }
            ANSWER_VALUE(AudioObjectID, found);
            break;
        }
        case kAudioPlugInPropertyResourceBundle: ANSWER_STRING(""); break;
        default: return kAudioHardwareUnknownPropertyError;
    }
    return 0;
}

static OSStatus DeviceProperty(AudioObjectID dev, const AudioObjectPropertyAddress* addr, bool fill, Answer* a) {
    bool mic = dev == kObjMicDevice;
    AudioObjectID stream = mic ? kObjMicStream : kObjFeedStream;
    AudioObjectPropertyScope ownScope = mic ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput;
    bool inScope = addr->mScope == kAudioObjectPropertyScopeGlobal || addr->mScope == ownScope;
    switch (addr->mSelector) {
        case kAudioObjectPropertyBaseClass: ANSWER_VALUE(AudioClassID, kAudioObjectClassID); break;
        case kAudioObjectPropertyClass: ANSWER_VALUE(AudioClassID, kAudioDeviceClassID); break;
        case kAudioObjectPropertyOwner: ANSWER_VALUE(AudioObjectID, kObjPlugIn); break;
        case kAudioObjectPropertyName: ANSWER_STRING(mic ? "Remote Microphone" : "Remote Microphone Feed"); break;
        case kAudioObjectPropertyManufacturer: ANSWER_STRING("Remote Mic"); break;
        case kAudioObjectPropertyOwnedObjects: AnswerIDs(a, &stream, inScope ? 1 : 0); break;
        case kAudioDevicePropertyDeviceUID: ANSWER_STRING(mic ? "RemoteMic:Mic" : "RemoteMic:Feed"); break;
        case kAudioDevicePropertyModelUID: ANSWER_STRING("RemoteMic:Model"); break;
        case kAudioDevicePropertyTransportType: ANSWER_VALUE(UInt32, kAudioDeviceTransportTypeVirtual); break;
        case kAudioDevicePropertyRelatedDevices: AnswerIDs(a, &dev, 1); break;
        case kAudioDevicePropertyClockDomain: ANSWER_VALUE(UInt32, CLOCK_DOMAIN); break;
        case kAudioDevicePropertyDeviceIsAlive: ANSWER_VALUE(UInt32, 1); break;
        case kAudioDevicePropertyDeviceIsRunning: {
            pthread_mutex_lock(&gStateLock);
            UInt32 running = (mic ? gMicIOCount : gFeedIOCount) > 0;
            pthread_mutex_unlock(&gStateLock);
            ANSWER_VALUE(UInt32, running);
            break;
        }
        // Only the microphone may become a default device (the user's choice in Sound settings).
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
            ANSWER_VALUE(UInt32, mic && addr->mScope == kAudioObjectPropertyScopeInput);
            break;
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: ANSWER_VALUE(UInt32, 0); break;
        case kAudioDevicePropertyLatency: ANSWER_VALUE(UInt32, 0); break;
        case kAudioDevicePropertyStreams: AnswerIDs(a, &stream, inScope ? 1 : 0); break;
        case kAudioObjectPropertyControlList: AnswerIDs(a, &stream, 0); break;
        case kAudioDevicePropertySafetyOffset: ANSWER_VALUE(UInt32, SAFETY_OFFSET); break;
        case kAudioDevicePropertyNominalSampleRate: ANSWER_VALUE(Float64, SAMPLE_RATE); break;
        case kAudioDevicePropertyAvailableNominalSampleRates: {
            AudioValueRange r = {SAMPLE_RATE, SAMPLE_RATE};
            ANSWER_VALUE(AudioValueRange, r);
            a->itemSize = sizeof(AudioValueRange);
            break;
        }
        case kAudioDevicePropertyIsHidden: ANSWER_VALUE(UInt32, !mic); break;
        case kAudioDevicePropertyZeroTimeStampPeriod: ANSWER_VALUE(UInt32, ZERO_TS_PERIOD); break;
        case kAudioDevicePropertyPreferredChannelsForStereo: {
            UInt32 pair[2] = {1, 1};
            a->size = sizeof(pair);
            if (fill) memcpy(a->data, pair, sizeof(pair));
            break;
        }
        case kAudioDevicePropertyPreferredChannelLayout: {
            AudioChannelLayout l;
            memset(&l, 0, sizeof(l));
            l.mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
            l.mNumberChannelDescriptions = 1;
            l.mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Mono;
            a->size = (UInt32)(offsetof(AudioChannelLayout, mChannelDescriptions) + sizeof(AudioChannelDescription));
            if (fill) memcpy(a->data, &l, a->size);
            break;
        }
        default: return kAudioHardwareUnknownPropertyError;
    }
    return 0;
}

static OSStatus StreamProperty(AudioObjectID stream, const AudioObjectPropertyAddress* addr, bool fill, Answer* a) {
    bool mic = stream == kObjMicStream;
    switch (addr->mSelector) {
        case kAudioObjectPropertyBaseClass: ANSWER_VALUE(AudioClassID, kAudioObjectClassID); break;
        case kAudioObjectPropertyClass: ANSWER_VALUE(AudioClassID, kAudioStreamClassID); break;
        case kAudioObjectPropertyOwner:
            ANSWER_VALUE(AudioObjectID, mic ? kObjMicDevice : kObjFeedDevice);
            break;
        case kAudioObjectPropertyOwnedObjects: AnswerIDs(a, &stream, 0); break;
        case kAudioStreamPropertyIsActive: ANSWER_VALUE(UInt32, 1); break;
        case kAudioStreamPropertyDirection: ANSWER_VALUE(UInt32, mic ? 1 : 0); break;
        case kAudioStreamPropertyTerminalType:
            ANSWER_VALUE(UInt32, mic ? kAudioStreamTerminalTypeMicrophone : kAudioStreamTerminalTypeLine);
            break;
        case kAudioStreamPropertyStartingChannel: ANSWER_VALUE(UInt32, 1); break;
        case kAudioStreamPropertyLatency: ANSWER_VALUE(UInt32, 0); break;
        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat: ANSWER_VALUE(AudioStreamBasicDescription, StreamFormat()); break;
        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats: {
            AudioStreamRangedDescription r = {StreamFormat(), {SAMPLE_RATE, SAMPLE_RATE}};
            ANSWER_VALUE(AudioStreamRangedDescription, r);
            a->itemSize = sizeof(AudioStreamRangedDescription);
            break;
        }
        default: return kAudioHardwareUnknownPropertyError;
    }
    return 0;
}

static OSStatus Property(AudioObjectID obj, const AudioObjectPropertyAddress* addr, UInt32 qualSize,
                         const void* qual, bool fill, Answer* a) {
    a->size = 0;
    a->itemSize = 0;
    if (obj == kObjPlugIn) return PlugInProperty(addr, qualSize, qual, fill, a);
    if (IsDevice(obj)) return DeviceProperty(obj, addr, fill, a);
    if (IsStream(obj)) return StreamProperty(obj, addr, fill, a);
    return kAudioHardwareBadObjectError;
}

// ---------------------------------------------------------------------------------------------------------------
// The driver interface

static AudioServerPlugInDriverInterface gInterface;
static AudioServerPlugInDriverInterface* gInterfacePtr = &gInterface;
static AudioServerPlugInDriverRef gDriver = &gInterfacePtr;

#define CHECK_DRIVER(d) \
    if ((d) != gDriver) return kAudioHardwareBadObjectError

static HRESULT QueryInterface(void* driver, REFIID uuid, LPVOID* out) {
    if (driver != gDriver || out == NULL) return kAudioHardwareBadObjectError;
    CFUUIDRef asked = CFUUIDCreateFromUUIDBytes(NULL, uuid);
    HRESULT result = E_NOINTERFACE;
    if (CFEqual(asked, IUnknownUUID) || CFEqual(asked, kAudioServerPlugInDriverInterfaceUUID)) {
        atomic_fetch_add(&gRefCount, 1);
        *out = gDriver;
        result = S_OK;
    }
    CFRelease(asked);
    return result;
}

static ULONG AddRef(void* driver) {
    if (driver != gDriver) return 0;
    return atomic_fetch_add(&gRefCount, 1) + 1;
}

static ULONG Release(void* driver) {
    if (driver != gDriver) return 0;
    // The object is static: it is never freed.
    ULONG old = atomic_load(&gRefCount);
    if (old == 0) return 0;
    return atomic_fetch_sub(&gRefCount, 1) - 1;
}

static OSStatus Initialize(AudioServerPlugInDriverRef driver, AudioServerPlugInHostRef host) {
    CHECK_DRIVER(driver);
    gHost = host;
    mach_timebase_info_data_t tb;
    mach_timebase_info(&tb);
    gHostTicksPerFrame = (1.0e9 / SAMPLE_RATE) * (Float64)tb.denom / (Float64)tb.numer;
    return 0;
}

static OSStatus CreateDevice(AudioServerPlugInDriverRef driver, CFDictionaryRef desc,
                             const AudioServerPlugInClientInfo* client, AudioObjectID* out) {
    (void)desc; (void)client; (void)out;
    CHECK_DRIVER(driver);
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus DestroyDevice(AudioServerPlugInDriverRef driver, AudioObjectID device) {
    (void)device;
    CHECK_DRIVER(driver);
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus AddDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                const AudioServerPlugInClientInfo* client) {
    (void)client;
    CHECK_DRIVER(driver);
    return IsDevice(device) ? 0 : kAudioHardwareBadObjectError;
}

static OSStatus RemoveDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                   const AudioServerPlugInClientInfo* client) {
    return AddDeviceClient(driver, device, client);
}

static OSStatus ConfigurationChange(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt64 action,
                                    void* info) {
    (void)action; (void)info;
    CHECK_DRIVER(driver);
    return IsDevice(device) ? 0 : kAudioHardwareBadObjectError;
}

static Boolean HasProperty(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                           const AudioObjectPropertyAddress* addr) {
    (void)pid;
    if (driver != gDriver || addr == NULL) return false;
    Answer a;
    return Property(obj, addr, 0, NULL, false, &a) == 0;
}

static OSStatus IsPropertySettable(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                   const AudioObjectPropertyAddress* addr, Boolean* out) {
    (void)pid;
    CHECK_DRIVER(driver);
    if (addr == NULL || out == NULL) return kAudioHardwareIllegalOperationError;
    Answer a;
    OSStatus err = Property(obj, addr, 0, NULL, false, &a);
    if (err != 0) return err;
    *out = (IsDevice(obj) && addr->mSelector == kAudioDevicePropertyNominalSampleRate) ||
           (IsStream(obj) && (addr->mSelector == kAudioStreamPropertyIsActive ||
                              addr->mSelector == kAudioStreamPropertyVirtualFormat ||
                              addr->mSelector == kAudioStreamPropertyPhysicalFormat));
    return 0;
}

static OSStatus GetPropertyDataSize(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                    const AudioObjectPropertyAddress* addr, UInt32 qualSize, const void* qual,
                                    UInt32* out) {
    (void)pid;
    CHECK_DRIVER(driver);
    if (addr == NULL || out == NULL) return kAudioHardwareIllegalOperationError;
    Answer a;
    OSStatus err = Property(obj, addr, qualSize, qual, false, &a);
    if (err == 0) *out = a.size;
    return err;
}

static OSStatus GetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                const AudioObjectPropertyAddress* addr, UInt32 qualSize, const void* qual,
                                UInt32 inSize, UInt32* outSize, void* out) {
    (void)pid;
    CHECK_DRIVER(driver);
    if (addr == NULL || outSize == NULL || out == NULL) return kAudioHardwareIllegalOperationError;
    // The size first, without creating anything: a caller with a short buffer must not leak a string.
    Answer a;
    OSStatus err = Property(obj, addr, qualSize, qual, false, &a);
    if (err != 0) return err;
    if (a.itemSize == 0 && inSize < a.size) return kAudioHardwareBadPropertySizeError;
    err = Property(obj, addr, qualSize, qual, true, &a);
    if (err != 0) return err;
    UInt32 n = a.size;
    if (n > inSize) n = inSize - inSize % a.itemSize;
    memcpy(out, a.data, n);
    *outSize = n;
    return 0;
}

static OSStatus SetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                const AudioObjectPropertyAddress* addr, UInt32 qualSize, const void* qual,
                                UInt32 inSize, const void* in) {
    Boolean settable = false;
    OSStatus err = IsPropertySettable(driver, obj, pid, addr, &settable);
    (void)qualSize; (void)qual;
    if (err != 0) return err;
    if (!settable) return kAudioHardwareUnsupportedOperationError;
    if (in == NULL) return kAudioHardwareIllegalOperationError;
    // There is one format and one rate: accept it, refuse anything else.
    switch (addr->mSelector) {
        case kAudioDevicePropertyNominalSampleRate:
            if (inSize != sizeof(Float64)) return kAudioHardwareBadPropertySizeError;
            return *(const Float64*)in == SAMPLE_RATE ? 0 : kAudioHardwareIllegalOperationError;
        case kAudioStreamPropertyIsActive:
            return inSize == sizeof(UInt32) ? 0 : kAudioHardwareBadPropertySizeError;
        default: {
            if (inSize != sizeof(AudioStreamBasicDescription)) return kAudioHardwareBadPropertySizeError;
            const AudioStreamBasicDescription* f = in;
            AudioStreamBasicDescription ours = StreamFormat();
            bool same = f->mSampleRate == ours.mSampleRate && f->mFormatID == ours.mFormatID &&
                        f->mChannelsPerFrame == ours.mChannelsPerFrame && f->mBitsPerChannel == ours.mBitsPerChannel;
            return same ? 0 : kAudioDeviceUnsupportedFormatError;
        }
    }
}

static OSStatus StartIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    (void)client;
    CHECK_DRIVER(driver);
    if (!IsDevice(device)) return kAudioHardwareBadObjectError;
    pthread_mutex_lock(&gStateLock);
    if (gMicIOCount == 0 && gFeedIOCount == 0) {
        RingReset();
        atomic_store(&gAnchorHostTime, mach_absolute_time());
        atomic_fetch_add(&gSeed, 1);
    }
    bool appeared = false;
    if (device == kObjMicDevice) {
        gMicIOCount++;
    } else {
        appeared = gFeedIOCount++ == 0;
    }
    pthread_mutex_unlock(&gStateLock);
    if (appeared) NotifyDeviceList();
    return 0;
}

static OSStatus StopIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    (void)client;
    CHECK_DRIVER(driver);
    if (!IsDevice(device)) return kAudioHardwareBadObjectError;
    pthread_mutex_lock(&gStateLock);
    UInt32* count = device == kObjMicDevice ? &gMicIOCount : &gFeedIOCount;
    bool gone = false;
    if (*count > 0) gone = --(*count) == 0 && device == kObjFeedDevice;
    // Its recorders are stopped by the host when the microphone leaves the list.
    if (gone) gMicIOCount = 0;
    pthread_mutex_unlock(&gStateLock);
    if (gone) NotifyDeviceList();
    return 0;
}

static OSStatus GetZeroTimeStamp(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                 Float64* sampleTime, UInt64* hostTime, UInt64* seed) {
    (void)client;
    CHECK_DRIVER(driver);
    if (!IsDevice(device)) return kAudioHardwareBadObjectError;
    // Both devices get the same answer: they share the clock.
    UInt64 anchor = atomic_load(&gAnchorHostTime);
    Float64 ticksPerPeriod = gHostTicksPerFrame * (Float64)ZERO_TS_PERIOD;
    UInt64 now = mach_absolute_time();
    UInt64 periods = now > anchor ? (UInt64)((Float64)(now - anchor) / ticksPerPeriod) : 0;
    *sampleTime = (Float64)(periods * ZERO_TS_PERIOD);
    *hostTime = anchor + (UInt64)((Float64)periods * ticksPerPeriod);
    *seed = atomic_load(&gSeed);
    return 0;
}

static OSStatus WillDoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                  UInt32 op, Boolean* will, Boolean* inPlace) {
    (void)client;
    CHECK_DRIVER(driver);
    if (!IsDevice(device)) return kAudioHardwareBadObjectError;
    if (will != NULL) {
        *will = (device == kObjMicDevice && op == kAudioServerPlugInIOOperationReadInput) ||
                (device == kObjFeedDevice && op == kAudioServerPlugInIOOperationWriteMix);
    }
    if (inPlace != NULL) *inPlace = true;
    return 0;
}

static OSStatus BeginEndIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                    UInt32 op, UInt32 frames, const AudioServerPlugInIOCycleInfo* cycle) {
    (void)client; (void)op; (void)frames; (void)cycle;
    CHECK_DRIVER(driver);
    return IsDevice(device) ? 0 : kAudioHardwareBadObjectError;
}

static OSStatus DoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, AudioObjectID stream,
                              UInt32 client, UInt32 op, UInt32 frames, const AudioServerPlugInIOCycleInfo* cycle,
                              void* mainBuffer, void* secondaryBuffer) {
    (void)stream; (void)client; (void)secondaryBuffer;
    CHECK_DRIVER(driver);
    if (cycle == NULL || mainBuffer == NULL) return kAudioHardwareIllegalOperationError;
    if (device == kObjMicDevice && op == kAudioServerPlugInIOOperationReadInput) {
        Float64 at = cycle->mInputTime.mSampleTime;
        if (at >= 0) {
            RingRead((UInt64)at, mainBuffer, frames);
        } else {
            memset(mainBuffer, 0, frames * sizeof(Float32));
        }
    } else if (device == kObjFeedDevice && op == kAudioServerPlugInIOOperationWriteMix) {
        Float64 at = cycle->mOutputTime.mSampleTime;
        if (at >= 0) RingWrite((UInt64)at, mainBuffer, frames);
    }
    return 0;
}

static AudioServerPlugInDriverInterface gInterface = {
    NULL,
    QueryInterface,
    AddRef,
    Release,
    Initialize,
    CreateDevice,
    DestroyDevice,
    AddDeviceClient,
    RemoveDeviceClient,
    ConfigurationChange,
    ConfigurationChange,
    HasProperty,
    IsPropertySettable,
    GetPropertyDataSize,
    GetPropertyData,
    SetPropertyData,
    StartIO,
    StopIO,
    GetZeroTimeStamp,
    WillDoIOOperation,
    BeginEndIOOperation,
    DoIOOperation,
    BeginEndIOOperation,
};

// The factory named in Info.plist (CFPlugInFactories).
__attribute__((visibility("default"))) void* RemoteMic_Create(CFAllocatorRef allocator, CFUUIDRef typeUUID) {
    (void)allocator;
    return CFEqual(typeUUID, kAudioServerPlugInTypeUUID) ? gDriver : NULL;
}
