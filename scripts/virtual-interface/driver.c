//! Provides the audio server with a virtual interface for input checks.
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <mach/mach_time.h>
#include <math.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define COUNT(array) (sizeof(array) / sizeof((array)[0]))

enum {
    first_device_id = kAudioObjectPlugInObject + 1,
    streams_per_direction = 16,
    objects_per_slot = 1 + 2 * streams_per_direction,
    zero_period = 16384,
    start_rate = 48000,
    frequency_step = 50,
};

_Static_assert(ATOMIC_INT_LOCK_FREE == 2 && ATOMIC_LLONG_LOCK_FREE == 2,
               "Clock reads must be lock-free.");

typedef struct {
    CFStringRef name;
    CFStringRef model_uid;
    UInt32 input_channels[streams_per_direction];
    UInt32 output_channels[streams_per_direction];
} Shape;

static const Shape shapes[] = {
    {
        .name = CFSTR("Test Interface stereo"),
        .model_uid = CFSTR("audio.moss.test-interface.stereo"),
        .input_channels = {2},
        .output_channels = {2},
    },
};

static const UInt32 rates[] = {44100, 48000, 88200, 96000, 176400, 192000};

typedef struct Client {
    struct Client *next;
    AudioServerPlugInClientInfo info;
    UInt32 starts;
} Client;

typedef struct {
    const Shape *shape;
    CFStringRef uid;
    atomic_uint rate;
    atomic_ullong anchor;
    atomic_ullong seed;
    Client *clients;
    UInt32 running_clients;
    UInt64 next_change;
    UInt64 pending_change;
    UInt32 pending_rate;
} DeviceSlot;

static DeviceSlot devices[] = {
    {.shape = &shapes[0], .uid = CFSTR("moss-test:stereo"), .rate = start_rate},
};

static pthread_mutex_t state_lock = PTHREAD_MUTEX_INITIALIZER;
static AudioServerPlugInHostRef host;
static mach_timebase_info_data_t timebase;
static AudioServerPlugInDriverInterface driver_interface;
static AudioServerPlugInDriverInterface *interface_pointer = &driver_interface;
static atomic_uint references;

typedef struct {
    bool input;
    UInt32 channels;
    UInt32 first_channel;
} Stream;

typedef enum { plug_in, device, stream } ObjectKind;

static const AudioClassID classes[] = {
    [plug_in] = kAudioPlugInClassID,
    [device] = kAudioDeviceClassID,
    [stream] = kAudioStreamClassID,
};

typedef struct {
    ObjectKind kind;
    DeviceSlot *slot;
    Stream stream;
} Object;

static AudioObjectID device_id(const DeviceSlot *slot)
{
    return first_device_id + (AudioObjectID)(slot - devices) * objects_per_slot;
}

static DeviceSlot *find_device(AudioObjectID id)
{
    if (id < first_device_id) {
        return NULL;
    }
    UInt32 offset = id - first_device_id;
    UInt32 index = offset / objects_per_slot;
    if (offset % objects_per_slot != 0 || index >= COUNT(devices) || !devices[index].shape) {
        return NULL;
    }
    return &devices[index];
}

static AudioObjectID stream_id(const DeviceSlot *slot, bool input, UInt32 index)
{
    return device_id(slot) + 1 + (input ? 0 : streams_per_direction) + index;
}

static bool find_stream(const Shape *shape, UInt32 index, Stream *result)
{
    bool input = index < streams_per_direction;
    const UInt32 *channels = input ? shape->input_channels : shape->output_channels;
    index %= streams_per_direction;
    if (channels[index] == 0) {
        return false;
    }
    UInt32 first_channel = 1;
    for (UInt32 i = 0; i < index; ++i) {
        first_channel += channels[i];
    }
    *result = (Stream){input, channels[index], first_channel};
    return true;
}

static bool find_object(AudioObjectID id, Object *result)
{
    if (id == kAudioObjectPlugInObject) {
        *result = (Object){.kind = plug_in};
        return true;
    }
    if (id < first_device_id) {
        return false;
    }
    UInt32 offset = id - first_device_id;
    UInt32 index = offset / objects_per_slot;
    UInt32 member = offset % objects_per_slot;
    if (index >= COUNT(devices) || !devices[index].shape) {
        return false;
    }
    DeviceSlot *slot = &devices[index];
    *result = (Object){.kind = member == 0 ? device : stream, .slot = slot};
    return member == 0 || find_stream(slot->shape, member - 1, &result->stream);
}

static bool supports_rate(Float64 rate)
{
    for (size_t i = 0; i < COUNT(rates); ++i) {
        if (rate == rates[i]) {
            return true;
        }
    }
    return false;
}

static AudioStreamBasicDescription stream_format(Stream stream_info, Float64 rate)
{
    UInt32 bytes_per_frame = stream_info.channels * sizeof(Float32);
    return (AudioStreamBasicDescription){
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian |
                        kAudioFormatFlagIsPacked,
        .mBytesPerPacket = bytes_per_frame,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = bytes_per_frame,
        .mChannelsPerFrame = stream_info.channels,
        .mBitsPerChannel = 32,
    };
}

static bool supports_format(Stream stream_info, AudioStreamBasicDescription format)
{
    if (!supports_rate(format.mSampleRate)) {
        return false;
    }
    AudioStreamBasicDescription expected = stream_format(stream_info, format.mSampleRate);
    return format.mFormatID == expected.mFormatID &&
           format.mFormatFlags == expected.mFormatFlags &&
           format.mBytesPerPacket == expected.mBytesPerPacket &&
           format.mFramesPerPacket == expected.mFramesPerPacket &&
           format.mBytesPerFrame == expected.mBytesPerFrame &&
           format.mChannelsPerFrame == expected.mChannelsPerFrame &&
           format.mBitsPerChannel == expected.mBitsPerChannel &&
           format.mReserved == 0;
}

static bool valid_driver(AudioServerPlugInDriverRef driver)
{
    return driver == &interface_pointer;
}

static OSStatus check_device(AudioServerPlugInDriverRef driver, AudioObjectID id,
                             DeviceSlot **slot)
{
    if (!valid_driver(driver) || !(*slot = find_device(id))) {
        return kAudioHardwareBadObjectError;
    }
    return kAudioHardwareNoError;
}

static void start_clock(DeviceSlot *slot)
{
    atomic_store(&slot->anchor, mach_absolute_time());
    atomic_fetch_add(&slot->seed, 1);
}

static OSStatus request_rate(DeviceSlot *slot, UInt32 rate)
{
    pthread_mutex_lock(&state_lock);
    if (slot->pending_change != 0) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareNotReadyError;
    }
    if (rate == atomic_load(&slot->rate)) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareNoError;
    }
    if (++slot->next_change == 0) {
        ++slot->next_change;
    }
    UInt64 action = slot->next_change;
    slot->pending_change = action;
    slot->pending_rate = rate;
    pthread_mutex_unlock(&state_lock);

    // The host can call back before the request returns.
    OSStatus status = host->RequestDeviceConfigurationChange(host, device_id(slot), action, NULL);
    if (status != kAudioHardwareNoError) {
        pthread_mutex_lock(&state_lock);
        if (slot->pending_change == action) {
            slot->pending_change = 0;
        }
        pthread_mutex_unlock(&state_lock);
    }
    return status;
}

static OSStatus complete_change(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                UInt64 action, bool perform)
{
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    pthread_mutex_lock(&state_lock);
    if (action == 0 || slot->pending_change != action) {
        status = kAudioHardwareIllegalOperationError;
    } else {
        if (perform) {
            bool running = slot->running_clients != 0;
            if (running) {
                atomic_fetch_add(&slot->seed, 1);
            }
            atomic_store(&slot->rate, slot->pending_rate);
            if (running) {
                start_clock(slot);
            }
        }
        slot->pending_change = 0;
    }
    pthread_mutex_unlock(&state_lock);
    return status;
}

static OSStatus STDMETHODCALLTYPE perform_change(AudioServerPlugInDriverRef driver,
                                                  AudioObjectID id, UInt64 action, void *info)
{
    (void)info;
    return complete_change(driver, id, action, true);
}

static OSStatus STDMETHODCALLTYPE abort_change(AudioServerPlugInDriverRef driver,
                                                AudioObjectID id, UInt64 action, void *info)
{
    (void)info;
    return complete_change(driver, id, action, false);
}

enum {
    global_scope = 1 << 0,
    input_scope = 1 << 1,
    output_scope = 1 << 2,
    direction_scopes = input_scope | output_scope,
    all_stream_scopes = global_scope | direction_scopes,
};

typedef enum {
    integer_value, string_value, base_class, object_class, owner, owned, published,
    translated, related, streams, empty_list, device_name, device_uid, model_uid,
    running, nominal_rate, available_rates, stereo_channels, direction, starting_channel,
    current_format, available_formats,
} ValueKind;

typedef enum { read_only, set_rate, set_format } Setter;

typedef struct {
    AudioObjectPropertySelector selector;
    unsigned scopes;
    ValueKind value;
    Setter setter;
    UInt32 number;
    CFStringRef text;
} Property;

#define VALUE(selector_, scopes_, value_) \
    {.selector = selector_, .scopes = scopes_, .value = value_}
#define INTEGER(selector_, scopes_, number_) \
    {.selector = selector_, .scopes = scopes_, .value = integer_value, .number = number_}
#define STRING(selector_, text_) \
    {.selector = selector_, .scopes = global_scope, .value = string_value, .text = CFSTR(text_)}

static const Property object_properties[] = {
    VALUE(kAudioObjectPropertyBaseClass, global_scope, base_class),
    VALUE(kAudioObjectPropertyClass, global_scope, object_class),
    VALUE(kAudioObjectPropertyOwner, global_scope, owner),
    STRING(kAudioObjectPropertyManufacturer, "Moss Test"),
};

static const Property plugin_properties[] = {
    VALUE(kAudioObjectPropertyOwnedObjects, global_scope, owned),
    STRING(kAudioPlugInPropertyBundleID, "audio.moss.test-interface"),
    STRING(kAudioPlugInPropertyResourceBundle, ""),
    VALUE(kAudioPlugInPropertyDeviceList, global_scope, published),
    VALUE(kAudioPlugInPropertyTranslateUIDToDevice, global_scope, translated),
    VALUE(kAudioPlugInPropertyBoxList, global_scope, empty_list),
    VALUE(kAudioPlugInPropertyClockDeviceList, global_scope, empty_list),
};

static const Property device_properties[] = {
    VALUE(kAudioObjectPropertyOwnedObjects, all_stream_scopes, owned),
    VALUE(kAudioObjectPropertyName, global_scope, device_name),
    VALUE(kAudioObjectPropertyModelName, global_scope, device_name),
    VALUE(kAudioDevicePropertyDeviceUID, global_scope, device_uid),
    VALUE(kAudioDevicePropertyModelUID, global_scope, model_uid),
    INTEGER(kAudioDevicePropertyTransportType, global_scope, kAudioDeviceTransportTypeVirtual),
    VALUE(kAudioDevicePropertyRelatedDevices, global_scope, related),
    INTEGER(kAudioDevicePropertyClockDomain, global_scope, 0),
    INTEGER(kAudioDevicePropertyDeviceIsAlive, global_scope, 1),
    VALUE(kAudioDevicePropertyDeviceIsRunning, global_scope, running),
    INTEGER(kAudioDevicePropertyDeviceCanBeDefaultDevice, direction_scopes, 1),
    INTEGER(kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, output_scope, 1),
    INTEGER(kAudioDevicePropertyLatency, direction_scopes, 0),
    VALUE(kAudioDevicePropertyStreams, all_stream_scopes, streams),
    VALUE(kAudioObjectPropertyControlList, global_scope, empty_list),
    INTEGER(kAudioDevicePropertySafetyOffset, direction_scopes, 0),
    {kAudioDevicePropertyNominalSampleRate, global_scope, nominal_rate, set_rate, 0, NULL},
    VALUE(kAudioDevicePropertyAvailableNominalSampleRates, global_scope, available_rates),
    INTEGER(kAudioDevicePropertyIsHidden, global_scope, 0),
    VALUE(kAudioDevicePropertyPreferredChannelsForStereo, direction_scopes, stereo_channels),
    INTEGER(kAudioDevicePropertyWantsStreamFormatsRestored, global_scope, 0),
    INTEGER(kAudioDevicePropertyZeroTimeStampPeriod, global_scope, zero_period),
    INTEGER(kAudioDevicePropertyClockAlgorithm, global_scope, kAudioDeviceClockAlgorithmRaw),
    INTEGER(kAudioDevicePropertyClockIsStable, global_scope, 1),
};

static const Property stream_properties[] = {
    VALUE(kAudioObjectPropertyOwnedObjects, global_scope, owned),
    INTEGER(kAudioStreamPropertyIsActive, global_scope, 1),
    VALUE(kAudioStreamPropertyDirection, global_scope, direction),
    INTEGER(kAudioStreamPropertyTerminalType, global_scope, kAudioStreamTerminalTypeUnknown),
    VALUE(kAudioStreamPropertyStartingChannel, global_scope, starting_channel),
    INTEGER(kAudioStreamPropertyLatency, global_scope, 0),
    {kAudioStreamPropertyVirtualFormat, global_scope, current_format, set_format, 0, NULL},
    {kAudioStreamPropertyPhysicalFormat, global_scope, current_format, set_format, 0, NULL},
    VALUE(kAudioStreamPropertyAvailableVirtualFormats, global_scope, available_formats),
    VALUE(kAudioStreamPropertyAvailablePhysicalFormats, global_scope, available_formats),
};

#undef VALUE
#undef INTEGER
#undef STRING

static const struct {
    const Property *properties;
    size_t count;
} kind_properties[] = {
    [plug_in] = {plugin_properties, COUNT(plugin_properties)},
    [device] = {device_properties, COUNT(device_properties)},
    [stream] = {stream_properties, COUNT(stream_properties)},
};

static unsigned scope_bit(AudioObjectPropertyScope scope)
{
    switch (scope) {
    case kAudioObjectPropertyScopeGlobal:
        return global_scope;
    case kAudioObjectPropertyScopeInput:
        return input_scope;
    case kAudioObjectPropertyScopeOutput:
        return output_scope;
    default:
        return 0;
    }
}

static const Property *property_in(const Property *properties, size_t count,
                                   AudioObjectPropertySelector selector, unsigned scope)
{
    for (size_t i = 0; i < count; ++i) {
        if (properties[i].selector == selector && (properties[i].scopes & scope) != 0) {
            return &properties[i];
        }
    }
    return NULL;
}

static OSStatus find_property(AudioServerPlugInDriverRef driver, AudioObjectID id,
                              const AudioObjectPropertyAddress *address, Object *object,
                              const Property **property)
{
    if (!valid_driver(driver) || !find_object(id, object)) {
        return kAudioHardwareBadObjectError;
    }
    if (!address || address->mElement != kAudioObjectPropertyElementMain) {
        return kAudioHardwareUnknownPropertyError;
    }
    unsigned scope = scope_bit(address->mScope);
    *property = property_in(object_properties, COUNT(object_properties), address->mSelector, scope);
    if (!*property) {
        *property = property_in(kind_properties[object->kind].properties,
                                kind_properties[object->kind].count, address->mSelector, scope);
    }
    return *property ? kAudioHardwareNoError : kAudioHardwareUnknownPropertyError;
}

static Boolean STDMETHODCALLTYPE has_property(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                                pid_t process, const AudioObjectPropertyAddress *address)
{
    (void)process;
    Object object;
    const Property *property;
    return find_property(driver, id, address, &object, &property) == kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE is_property_settable(AudioServerPlugInDriverRef driver,
                                                        AudioObjectID id, pid_t process,
                                                        const AudioObjectPropertyAddress *address,
                                                        Boolean *settable)
{
    (void)process;
    Object object;
    const Property *property;
    OSStatus status = find_property(driver, id, address, &object, &property);
    if (status == kAudioHardwareNoError) {
        *settable = property->setter != read_only;
    }
    return status;
}

typedef struct {
    UInt32 size;
    const void *data;
} Qualifier;

static OSStatus check_qualifier(ValueKind value, Qualifier qualifier)
{
    if (qualifier.size != 0 && !qualifier.data) {
        return kAudioHardwareBadPropertySizeError;
    }
    switch (value) {
    case owned:
        if (qualifier.size % sizeof(AudioClassID) != 0) {
            return kAudioHardwareBadPropertySizeError;
        }
        break;
    case translated: {
        if (qualifier.size != sizeof(CFStringRef)) {
            return kAudioHardwareBadPropertySizeError;
        }
        CFStringRef uid;
        memcpy(&uid, qualifier.data, sizeof(uid));
        if (!uid || CFGetTypeID(uid) != CFStringGetTypeID()) {
            return kAudioHardwareIllegalOperationError;
        }
        break;
    }
    default:
        if (qualifier.size != 0) {
            return kAudioHardwareBadPropertySizeError;
        }
        break;
    }
    return kAudioHardwareNoError;
}

static bool matches_class(Qualifier qualifier, AudioClassID class_id)
{
    if (qualifier.size == 0) {
        return true;
    }
    const unsigned char *bytes = qualifier.data;
    for (UInt32 offset = 0; offset < qualifier.size; offset += sizeof(AudioClassID)) {
        AudioClassID filter;
        memcpy(&filter, bytes + offset, sizeof(filter));
        if (filter == class_id || filter == kAudioObjectClassID ||
            filter == kAudioObjectClassIDWildcard) {
            return true;
        }
    }
    return false;
}

typedef struct {
    bool size_only;
    UInt32 capacity;
    UInt32 *size;
    void *data;
} PropertyBuffer;

static OSStatus copy_items(PropertyBuffer buffer, const void *items, UInt32 count, UInt32 item_size)
{
    if (!buffer.size_only && count > buffer.capacity / item_size) {
        count = buffer.capacity / item_size;
    }
    *buffer.size = count * item_size;
    if (!buffer.size_only && *buffer.size != 0) {
        memcpy(buffer.data, items, *buffer.size);
    }
    return kAudioHardwareNoError;
}

static OSStatus copy_scalar(PropertyBuffer buffer, const void *value, UInt32 size)
{
    if (!buffer.size_only && buffer.capacity < size) {
        return kAudioHardwareBadPropertySizeError;
    }
    return copy_items(buffer, value, 1, size);
}

static OSStatus copy_uint(PropertyBuffer buffer, UInt32 value)
{
    return copy_scalar(buffer, &value, sizeof(value));
}

static OSStatus copy_string(PropertyBuffer buffer, CFStringRef text)
{
    OSStatus status = copy_scalar(buffer, &text, sizeof(text));
    if (status == kAudioHardwareNoError && !buffer.size_only) {
        CFRetain(text);
    }
    return status;
}

static AudioObjectID owner_id(Object object)
{
    switch (object.kind) {
    case plug_in:
        // The system object is outside the driver's object IDs.
        return kAudioObjectUnknown;
    case device:
        return kAudioObjectPlugInObject;
    case stream:
        return device_id(object.slot);
    }
    return kAudioObjectUnknown;
}

static OSStatus read_device_ids(PropertyBuffer buffer, Qualifier qualifier)
{
    AudioObjectID ids[COUNT(devices)];
    UInt32 count = 0;
    if (matches_class(qualifier, kAudioDeviceClassID)) {
        for (size_t i = 0; i < COUNT(devices); ++i) {
            if (devices[i].shape) {
                ids[count++] = device_id(&devices[i]);
            }
        }
    }
    return copy_items(buffer, ids, count, sizeof(ids[0]));
}

static OSStatus translate_uid(PropertyBuffer buffer, Qualifier qualifier)
{
    CFStringRef uid;
    memcpy(&uid, qualifier.data, sizeof(uid));
    for (size_t i = 0; i < COUNT(devices); ++i) {
        if (devices[i].shape && CFEqual(uid, devices[i].uid)) {
            return copy_uint(buffer, device_id(&devices[i]));
        }
    }
    return copy_uint(buffer, kAudioObjectUnknown);
}

static OSStatus read_stream_ids(PropertyBuffer buffer, const DeviceSlot *slot, unsigned scope,
                                Qualifier qualifier)
{
    AudioObjectID ids[2 * streams_per_direction];
    UInt32 count = 0;
    if (matches_class(qualifier, kAudioStreamClassID)) {
        for (UInt32 i = 0; i < 2 * streams_per_direction; ++i) {
            bool input = i < streams_per_direction;
            const UInt32 *channels = input ? slot->shape->input_channels : slot->shape->output_channels;
            UInt32 index = i % streams_per_direction;
            if (channels[index] != 0 && (scope == global_scope ||
                                         scope == (input ? input_scope : output_scope))) {
                ids[count++] = stream_id(slot, input, index);
            }
        }
    }
    return copy_items(buffer, ids, count, sizeof(ids[0]));
}

static OSStatus read_rates(PropertyBuffer buffer)
{
    AudioValueRange ranges[COUNT(rates)];
    for (size_t i = 0; i < COUNT(rates); ++i) {
        ranges[i] = (AudioValueRange){rates[i], rates[i]};
    }
    return copy_items(buffer, ranges, COUNT(ranges), sizeof(ranges[0]));
}

static OSStatus read_formats(PropertyBuffer buffer, Stream stream_info)
{
    AudioStreamRangedDescription formats[COUNT(rates)];
    for (size_t i = 0; i < COUNT(rates); ++i) {
        formats[i] = (AudioStreamRangedDescription){
            .mFormat = stream_format(stream_info, rates[i]),
            .mSampleRateRange = {rates[i], rates[i]},
        };
    }
    return copy_items(buffer, formats, COUNT(formats), sizeof(formats[0]));
}

static UInt32 device_running(DeviceSlot *slot)
{
    pthread_mutex_lock(&state_lock);
    UInt32 running = slot->running_clients != 0;
    pthread_mutex_unlock(&state_lock);
    return running;
}

static OSStatus read_property_value(PropertyBuffer buffer, Object object, const Property *property,
                                    unsigned scope, Qualifier qualifier)
{
    switch (property->value) {
    case integer_value:
        return copy_uint(buffer, property->number);
    case string_value:
        return copy_string(buffer, property->text);
    case base_class:
        return copy_uint(buffer, kAudioObjectClassID);
    case object_class:
        return copy_uint(buffer, classes[object.kind]);
    case owner:
        return copy_uint(buffer, owner_id(object));
    case owned:
        if (object.kind == plug_in) {
            return read_device_ids(buffer, qualifier);
        }
        if (object.kind == stream) {
            return copy_items(buffer, NULL, 0, sizeof(AudioObjectID));
        }
        return read_stream_ids(buffer, object.slot, scope, qualifier);
    case published:
        return read_device_ids(buffer, qualifier);
    case translated:
        return translate_uid(buffer, qualifier);
    case related: {
        AudioObjectID id = device_id(object.slot);
        return copy_items(buffer, &id, 1, sizeof(id));
    }
    case streams:
        return read_stream_ids(buffer, object.slot, scope, qualifier);
    case empty_list:
        return copy_items(buffer, NULL, 0, sizeof(AudioObjectID));
    case device_name:
        return copy_string(buffer, object.slot->shape->name);
    case device_uid:
        return copy_string(buffer, object.slot->uid);
    case model_uid:
        return copy_string(buffer, object.slot->shape->model_uid);
    case running:
        return copy_uint(buffer, device_running(object.slot));
    case nominal_rate: {
        Float64 rate = atomic_load(&object.slot->rate);
        return copy_scalar(buffer, &rate, sizeof(rate));
    }
    case available_rates:
        return read_rates(buffer);
    case stereo_channels: {
        const UInt32 channels[] = {1, 2};
        return copy_scalar(buffer, channels, sizeof(channels));
    }
    case direction:
        return copy_uint(buffer, object.stream.input);
    case starting_channel:
        return copy_uint(buffer, object.stream.first_channel);
    case current_format: {
        AudioStreamBasicDescription format = stream_format(object.stream, atomic_load(&object.slot->rate));
        return copy_scalar(buffer, &format, sizeof(format));
    }
    case available_formats:
        return read_formats(buffer, object.stream);
    }
    return kAudioHardwareUnknownPropertyError;
}

static OSStatus read_property(AudioServerPlugInDriverRef driver, AudioObjectID id,
                              const AudioObjectPropertyAddress *address, Qualifier qualifier,
                              PropertyBuffer buffer)
{
    *buffer.size = 0;
    Object object;
    const Property *property;
    OSStatus status = find_property(driver, id, address, &object, &property);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    status = check_qualifier(property->value, qualifier);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    return read_property_value(buffer, object, property, scope_bit(address->mScope), qualifier);
}

static OSStatus STDMETHODCALLTYPE get_property_size(AudioServerPlugInDriverRef driver,
                                                     AudioObjectID id, pid_t process,
                                                     const AudioObjectPropertyAddress *address,
                                                     UInt32 qualifier_size, const void *qualifier,
                                                     UInt32 *size)
{
    (void)process;
    return read_property(driver, id, address, (Qualifier){qualifier_size, qualifier},
                         (PropertyBuffer){.size_only = true, .size = size});
}

static OSStatus STDMETHODCALLTYPE get_property(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                                pid_t process, const AudioObjectPropertyAddress *address,
                                                UInt32 qualifier_size, const void *qualifier,
                                                UInt32 capacity, UInt32 *size, void *data)
{
    (void)process;
    return read_property(driver, id, address, (Qualifier){qualifier_size, qualifier},
                         (PropertyBuffer){.capacity = capacity, .size = size, .data = data});
}

static OSStatus STDMETHODCALLTYPE set_property(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                                pid_t process, const AudioObjectPropertyAddress *address,
                                                UInt32 qualifier_size, const void *qualifier,
                                                UInt32 size, const void *data)
{
    (void)process;
    (void)qualifier;
    Object object;
    const Property *property;
    OSStatus status = find_property(driver, id, address, &object, &property);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    if (property->setter == read_only) {
        return kAudioHardwareIllegalOperationError;
    }
    if (qualifier_size != 0) {
        return kAudioHardwareBadPropertySizeError;
    }
    Float64 rate;
    if (property->setter == set_rate) {
        if (size != sizeof(rate)) {
            return kAudioHardwareBadPropertySizeError;
        }
        memcpy(&rate, data, sizeof(rate));
        if (!supports_rate(rate)) {
            return kAudioHardwareIllegalOperationError;
        }
    } else {
        AudioStreamBasicDescription format;
        if (size != sizeof(format)) {
            return kAudioHardwareBadPropertySizeError;
        }
        memcpy(&format, data, sizeof(format));
        if (!supports_format(object.stream, format)) {
            return kAudioDeviceUnsupportedFormatError;
        }
        rate = format.mSampleRate;
    }
    return request_rate(object.slot, (UInt32)rate);
}

static ULONG STDMETHODCALLTYPE add_ref(void *driver)
{
    if (!valid_driver(driver)) {
        return 0;
    }
    return atomic_fetch_add_explicit(&references, 1, memory_order_relaxed) + 1;
}

static ULONG STDMETHODCALLTYPE release(void *driver)
{
    if (!valid_driver(driver)) {
        return 0;
    }
    return atomic_fetch_sub_explicit(&references, 1, memory_order_relaxed) - 1;
}

static HRESULT STDMETHODCALLTYPE query_interface(void *driver, REFIID uuid_bytes, LPVOID *result)
{
    if (!result) {
        return E_POINTER;
    }
    *result = NULL;
    if (!valid_driver(driver)) {
        return E_NOINTERFACE;
    }
    CFUUIDRef uuid = CFUUIDCreateFromUUIDBytes(kCFAllocatorDefault, uuid_bytes);
    if (!uuid) {
        return E_OUTOFMEMORY;
    }
    bool supported = CFEqual(uuid, IUnknownUUID) || CFEqual(uuid, kAudioServerPlugInDriverInterfaceUUID);
    CFRelease(uuid);
    if (!supported) {
        return E_NOINTERFACE;
    }
    add_ref(driver);
    *result = driver;
    return S_OK;
}

static OSStatus STDMETHODCALLTYPE initialize(AudioServerPlugInDriverRef driver,
                                              AudioServerPlugInHostRef new_host)
{
    if (!valid_driver(driver)) {
        return kAudioHardwareBadObjectError;
    }
    if (mach_timebase_info(&timebase) != 0 || timebase.numer == 0 || timebase.denom == 0) {
        return kAudioHardwareUnspecifiedError;
    }
    host = new_host;
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE create_device(AudioServerPlugInDriverRef driver,
                                                 CFDictionaryRef description,
                                                 const AudioServerPlugInClientInfo *client,
                                                 AudioObjectID *id)
{
    (void)description;
    (void)client;
    *id = kAudioObjectUnknown;
    return valid_driver(driver) ? kAudioHardwareUnsupportedOperationError : kAudioHardwareBadObjectError;
}

static OSStatus STDMETHODCALLTYPE destroy_device(AudioServerPlugInDriverRef driver, AudioObjectID id)
{
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    return status == kAudioHardwareNoError ? kAudioHardwareUnsupportedOperationError : status;
}

static Client **client_link(DeviceSlot *slot, UInt32 client_id)
{
    Client **link = &slot->clients;
    while (*link && (*link)->info.mClientID != client_id) {
        link = &(*link)->next;
    }
    return link;
}

static void free_client(Client *client)
{
    if (client->info.mBundleID) {
        CFRelease(client->info.mBundleID);
    }
    free(client);
}

static OSStatus STDMETHODCALLTYPE add_client(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                              const AudioServerPlugInClientInfo *info)
{
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    Client *client = malloc(sizeof(*client));
    if (!client) {
        return kAudioHardwareUnspecifiedError;
    }
    *client = (Client){.info = *info};
    if (client->info.mBundleID) {
        CFRetain(client->info.mBundleID);
    }

    pthread_mutex_lock(&state_lock);
    if (*client_link(slot, info->mClientID)) {
        pthread_mutex_unlock(&state_lock);
        free_client(client);
        return kAudioHardwareIllegalOperationError;
    }
    client->next = slot->clients;
    slot->clients = client;
    pthread_mutex_unlock(&state_lock);
    return kAudioHardwareNoError;
}

static bool end_client_io(DeviceSlot *slot)
{
    if (--slot->running_clients != 0) {
        return false;
    }
    atomic_fetch_add(&slot->seed, 1);
    return true;
}

static void notify_running(AudioObjectID id)
{
    const AudioObjectPropertyAddress address = {
        kAudioDevicePropertyDeviceIsRunning,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    host->PropertiesChanged(host, id, 1, &address);
}

static OSStatus STDMETHODCALLTYPE remove_client(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                                 const AudioServerPlugInClientInfo *info)
{
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    pthread_mutex_lock(&state_lock);
    Client **link = client_link(slot, info->mClientID);
    Client *client = *link;
    if (!client) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareIllegalOperationError;
    }
    *link = client->next;
    bool stopped = client->starts != 0 && end_client_io(slot);
    pthread_mutex_unlock(&state_lock);

    free_client(client);
    if (stopped) {
        notify_running(id);
    }
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE start_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                            UInt32 client_id)
{
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    pthread_mutex_lock(&state_lock);
    Client *client = *client_link(slot, client_id);
    if (!client || client->starts == UINT32_MAX) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareIllegalOperationError;
    }
    bool started = false;
    if (client->starts == 0) {
        started = slot->running_clients == 0;
        ++slot->running_clients;
    }
    ++client->starts;
    if (started) {
        start_clock(slot);
    }
    pthread_mutex_unlock(&state_lock);

    if (started) {
        notify_running(id);
    }
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE stop_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                           UInt32 client_id)
{
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    pthread_mutex_lock(&state_lock);
    Client *client = *client_link(slot, client_id);
    if (!client || client->starts == 0) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareIllegalOperationError;
    }
    bool stopped = --client->starts == 0 && end_client_io(slot);
    pthread_mutex_unlock(&state_lock);

    if (stopped) {
        notify_running(id);
    }
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE get_zero_timestamp(AudioServerPlugInDriverRef driver,
                                                      AudioObjectID id, UInt32 client_id,
                                                      Float64 *sample_time, UInt64 *host_time,
                                                      UInt64 *seed)
{
    (void)client_id;
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    // An even seed means there is no active timeline.
    UInt64 generation = atomic_load(&slot->seed);
    if ((generation & 1) == 0) {
        return kAudioHardwareNotRunningError;
    }
    UInt64 anchor = atomic_load(&slot->anchor);
    UInt32 rate = atomic_load(&slot->rate);
    UInt64 now = mach_absolute_time();
    if (generation != atomic_load(&slot->seed)) {
        return kAudioHardwareNotRunningError;
    }

    // Each boundary is rounded up from the anchor, so rounding cannot build up.
    unsigned __int128 numerator = (unsigned __int128)zero_period * 1000000000 * timebase.denom;
    UInt64 denominator = (UInt64)rate * timebase.numer;
    unsigned __int128 periods = (unsigned __int128)(now - anchor) * denominator / numerator;
    UInt64 ticks = (UInt64)((periods * numerator + denominator - 1) / denominator);
    *sample_time = (Float64)(periods * zero_period);
    *host_time = anchor + ticks;
    *seed = generation;
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE will_do_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                              UInt32 client_id, UInt32 operation, Boolean *will_do,
                                              Boolean *in_place)
{
    (void)client_id;
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    *will_do = (operation == kAudioServerPlugInIOOperationReadInput && slot->shape->input_channels[0] != 0) ||
               (operation == kAudioServerPlugInIOOperationWriteMix && slot->shape->output_channels[0] != 0);
    *in_place = *will_do;
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE io_boundary(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                               UInt32 client_id, UInt32 operation, UInt32 frames,
                                               const AudioServerPlugInIOCycleInfo *cycle)
{
    (void)client_id;
    (void)operation;
    (void)frames;
    (void)cycle;
    DeviceSlot *slot;
    return check_device(driver, id, &slot);
}

static void fill_input(Float32 *samples, UInt32 frames, Stream stream_info, Float64 sample_time,
                       UInt32 rate)
{
    // All tones repeat after this many frames, even across gaps in IO.
    UInt32 period = rate / frequency_step;
    Float64 whole = floor(sample_time);
    Float64 fraction = sample_time - whole;
    SInt32 phase = (SInt32)fmod(whole, period);
    if (phase < 0) {
        phase += (SInt32)period;
    }
    const Float64 radians_per_frame_hz = 6.2831853071795864769 / rate;
    for (UInt32 frame = 0; frame < frames; ++frame) {
        Float64 angle_per_hz = (phase + fraction) * radians_per_frame_hz;
        for (UInt32 channel = 0; channel < stream_info.channels; ++channel) {
            UInt32 frequency = 400 + frequency_step * (stream_info.first_channel - 1 + channel);
            *samples++ = (Float32)(0.25 * sin(angle_per_hz * frequency));
        }
        if (++phase == (SInt32)period) {
            phase = 0;
        }
    }
}

static OSStatus STDMETHODCALLTYPE do_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                         AudioObjectID stream_object_id, UInt32 client_id,
                                         UInt32 operation, UInt32 frames,
                                         const AudioServerPlugInIOCycleInfo *cycle,
                                         void *main_buffer, void *secondary_buffer)
{
    (void)client_id;
    (void)secondary_buffer;
    DeviceSlot *slot;
    OSStatus status = check_device(driver, id, &slot);
    if (status != kAudioHardwareNoError) {
        return status;
    }
    Object object;
    if (!find_object(stream_object_id, &object) || object.kind != stream || object.slot != slot) {
        return kAudioHardwareBadObjectError;
    }
    if (operation == kAudioServerPlugInIOOperationWriteMix && !object.stream.input) {
        return kAudioHardwareNoError;
    }
    if (operation != kAudioServerPlugInIOOperationReadInput || !object.stream.input) {
        return kAudioHardwareUnsupportedOperationError;
    }
    if (frames != 0) {
        if (!main_buffer || !isfinite(cycle->mInputTime.mSampleTime)) {
            return kAudioHardwareIllegalOperationError;
        }
        fill_input(main_buffer, frames, object.stream, cycle->mInputTime.mSampleTime,
                   atomic_load(&slot->rate));
    }
    return kAudioHardwareNoError;
}

static AudioServerPlugInDriverInterface driver_interface = {
    ._reserved = NULL,
    .QueryInterface = query_interface,
    .AddRef = add_ref,
    .Release = release,
    .Initialize = initialize,
    .CreateDevice = create_device,
    .DestroyDevice = destroy_device,
    .AddDeviceClient = add_client,
    .RemoveDeviceClient = remove_client,
    .PerformDeviceConfigurationChange = perform_change,
    .AbortDeviceConfigurationChange = abort_change,
    .HasProperty = has_property,
    .IsPropertySettable = is_property_settable,
    .GetPropertyDataSize = get_property_size,
    .GetPropertyData = get_property,
    .SetPropertyData = set_property,
    .StartIO = start_io,
    .StopIO = stop_io,
    .GetZeroTimeStamp = get_zero_timestamp,
    .WillDoIOOperation = will_do_io,
    .BeginIOOperation = io_boundary,
    .DoIOOperation = do_io,
    .EndIOOperation = io_boundary,
};

__attribute__((visibility("default")))
void *MossTestInterfaceFactory(CFAllocatorRef allocator, CFUUIDRef type)
{
    (void)allocator;
    if (!type || !CFEqual(type, kAudioServerPlugInTypeUUID)) {
        return NULL;
    }
    add_ref(&interface_pointer);
    return &interface_pointer;
}
