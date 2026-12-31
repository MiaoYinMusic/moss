//! A virtual audio interface for tests: an AudioServerPlugIn whose devices have the shapes of
//! shapes.h. Each input channel carries a sine of its own, 400 Hz and 50 Hz more per channel.
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <dispatch/dispatch.h>
#include <mach/mach_time.h>
#include <math.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "shapes.h"

enum {
    first_device_id = kAudioObjectPlugInObject + 1,
    objects_per_device = 1 + input_slots + 1,
    alive_bit = 1 << 3,
    zero_period = 16384,
    frequency_step = 50,
};

_Static_assert(ATOMIC_INT_LOCK_FREE == 2 && ATOMIC_LLONG_LOCK_FREE == 2,
               "IO atomics must be lock-free.");
_Static_assert(COUNT(rates) <= alive_bit, "The rate index must fit in the device state.");

typedef struct Client {
    struct Client *next;
    AudioServerPlugInClientInfo info;
    UInt32 starts;
} Client;

static void free_client(Client *client)
{
    if (client) {
        if (client->info.mBundleID) {
            CFRelease(client->info.mBundleID);
        }
        free(client);
    }
}

typedef struct {
    // IO reads the ID, rate and alive flag together.
    atomic_ullong state;
    atomic_ullong anchor;
    atomic_ullong seed;
    atomic_ullong buffers;
    Client *clients;
    UInt32 running_clients;
    UInt64 pending_change;
    unsigned pending_rate;
} DeviceSlot;

static DeviceSlot devices[COUNT(shapes)];
static UInt64 next_device_id = first_device_id;
static UInt64 next_change;
static dispatch_queue_t changes;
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
    DeviceSlot *slot;
    UInt64 state;
} Device;

typedef struct {
    ObjectKind kind;
    Device device;
    unsigned member;
    Stream stream;
} Object;

static AudioObjectID device_id(Device view)
{
    return (AudioObjectID)(view.state >> 32);
}

static bool is_alive(Device view)
{
    return (view.state & alive_bit) != 0;
}

static unsigned rate_index(Device view)
{
    return (unsigned)(view.state & (alive_bit - 1));
}

static const Shape *shape_of(Device view)
{
    return &shapes[view.slot - devices];
}

static Device find_device(AudioObjectID id)
{
    if (id >= first_device_id && (id - first_device_id) % objects_per_device == 0) {
        for (size_t i = 0; i < COUNT(devices); ++i) {
            Device view = {&devices[i], atomic_load(&devices[i].state)};
            if (device_id(view) == id) {
                return view;
            }
        }
    }
    return (Device){0};
}

static bool find_stream(const Shape *shape, unsigned rate, unsigned member, Stream *result)
{
    if (member == input_slots + 1) {
        *result = (Stream){false, output_channels, 1};
        return true;
    }
    if (member == 0 || member > input_slots) {
        return false;
    }
    const UInt32 *channels = input_layout(shape, rate);
    unsigned index = member - 1;
    if (channels[index] == 0) {
        return false;
    }
    UInt32 first_channel = 1;
    for (unsigned i = 0; i < index; ++i) {
        first_channel += channels[i];
    }
    *result = (Stream){true, channels[index], first_channel};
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
    unsigned member = (id - first_device_id) % objects_per_device;
    Device view = find_device(id - member);
    if (!view.slot) {
        return false;
    }
    *result = (Object){.kind = member == 0 ? device : stream, .device = view, .member = member};
    return member == 0 || find_stream(shape_of(view), rate_index(view), member, &result->stream);
}

static int index_of_rate(Float64 rate)
{
    for (unsigned i = 0; i < COUNT(rates); ++i) {
        if (rate == rates[i]) {
            return (int)i;
        }
    }
    return -1;
}

static AudioStreamBasicDescription stream_format(Stream stream_info, Float64 rate, bool int24)
{
    UInt32 bytes_per_frame = stream_info.channels * (int24 ? 3 : sizeof(Float32));
    return (AudioStreamBasicDescription){
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = (int24 ? kAudioFormatFlagIsSignedInteger : kAudioFormatFlagIsFloat) |
                        kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
        .mBytesPerPacket = bytes_per_frame,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = bytes_per_frame,
        .mChannelsPerFrame = stream_info.channels,
        .mBitsPerChannel = int24 ? 24 : 32,
    };
}

static bool supports_format(Object object, AudioStreamBasicDescription format, bool physical,
                            unsigned rate)
{
    Stream layout;
    const Shape *shape = shape_of(object.device);
    if (!find_stream(shape, rate, object.member, &layout)) {
        return false;
    }
    AudioStreamBasicDescription expected = stream_format(layout, rates[rate],
                                                         physical && shape->packed_int24);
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

static Device live_device(AudioServerPlugInDriverRef driver, AudioObjectID id)
{
    Device view = valid_driver(driver) ? find_device(id) : (Device){0};
    return is_alive(view) ? view : (Device){0};
}

static void start_clock(DeviceSlot *slot)
{
    atomic_store(&slot->anchor, mach_absolute_time());
    atomic_fetch_add(&slot->seed, 1);
}

static OSStatus complete_change(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                UInt64 action, bool perform)
{
    pthread_mutex_lock(&state_lock);
    Device view = live_device(driver, id);
    DeviceSlot *slot = view.slot;
    OSStatus status = kAudioHardwareBadObjectError;
    if (slot) {
        status = kAudioHardwareIllegalOperationError;
        if (action != 0 && slot->pending_change == action) {
            if (perform) {
                bool running = slot->running_clients != 0;
                if (running) {
                    atomic_fetch_add(&slot->seed, 1);
                }
                atomic_store(&slot->state, (view.state & ~(UInt64)(alive_bit - 1)) |
                                           slot->pending_rate);
                if (running) {
                    start_clock(slot);
                }
            }
            slot->pending_change = 0;
            status = kAudioHardwareNoError;
        }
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
    alive, running, nominal_rate, available_rates, stereo_channels, direction, starting_channel,
    current_format, available_formats, custom_info, device_command,
} ValueKind;

typedef enum { read_only, set_rate, set_format, set_command } Setter;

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
    STRING(kAudioPlugInPropertyBundleID, TEST_BUNDLE_ID),
    STRING(kAudioPlugInPropertyResourceBundle, ""),
    VALUE(kAudioPlugInPropertyDeviceList, global_scope, published),
    VALUE(kAudioPlugInPropertyTranslateUIDToDevice, global_scope, translated),
    VALUE(kAudioPlugInPropertyBoxList, global_scope, empty_list),
    VALUE(kAudioPlugInPropertyClockDeviceList, global_scope, empty_list),
    VALUE(kAudioObjectPropertyCustomPropertyInfoList, global_scope, custom_info),
    {interface_command, global_scope, device_command, set_command, 0, NULL},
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
    VALUE(kAudioDevicePropertyDeviceIsAlive, global_scope, alive),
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
        return device_id(object.device);
    }
    return kAudioObjectUnknown;
}

static OSStatus read_device_ids(PropertyBuffer buffer, Qualifier qualifier)
{
    AudioObjectID ids[COUNT(devices)];
    UInt32 count = 0;
    if (matches_class(qualifier, kAudioDeviceClassID)) {
        for (size_t i = 0; i < COUNT(devices); ++i) {
            AudioObjectID id = device_id((Device){&devices[i], atomic_load(&devices[i].state)});
            if (id != kAudioObjectUnknown) {
                ids[count++] = id;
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
        if (CFEqual(uid, shapes[i].uid)) {
            return copy_uint(buffer, device_id((Device){&devices[i], atomic_load(&devices[i].state)}));
        }
    }
    return copy_uint(buffer, kAudioObjectUnknown);
}

static OSStatus read_stream_ids(PropertyBuffer buffer, Device view, unsigned scope,
                                Qualifier qualifier)
{
    AudioObjectID ids[objects_per_device - 1];
    UInt32 count = 0;
    if (matches_class(qualifier, kAudioStreamClassID)) {
        for (unsigned member = 1; member < objects_per_device; ++member) {
            Stream layout;
            if (find_stream(shape_of(view), rate_index(view), member, &layout) &&
                (scope == global_scope || scope == (layout.input ? input_scope : output_scope))) {
                ids[count++] = device_id(view) + member;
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

static OSStatus read_formats(PropertyBuffer buffer, Object object, bool int24)
{
    AudioStreamRangedDescription formats[COUNT(rates)];
    UInt32 count = 0;
    for (unsigned i = 0; i < COUNT(rates); ++i) {
        Stream layout;
        if (find_stream(shape_of(object.device), i, object.member, &layout)) {
            formats[count++] = (AudioStreamRangedDescription){
                .mFormat = stream_format(layout, rates[i], int24),
                .mSampleRateRange = {rates[i], rates[i]},
            };
        }
    }
    return copy_items(buffer, formats, count, sizeof(formats[0]));
}

static OSStatus read_device_status(PropertyBuffer buffer)
{
    if (buffer.size_only) {
        return copy_scalar(buffer, NULL, sizeof(CFStringRef));
    }
    CFMutableStringRef lines = CFStringCreateMutable(kCFAllocatorDefault, 0);
    if (!lines) {
        return kAudioHardwareUnspecifiedError;
    }
    for (size_t i = 0; i < COUNT(devices); ++i) {
        DeviceSlot *slot = &devices[i];
        Device view = {slot, atomic_load(&slot->state)};
        if (device_id(view) != kAudioObjectUnknown) {
            CFStringAppendFormat(lines, NULL, CFSTR("%s %u %u %llu\n"), shapes[i].name,
                                 rates[rate_index(view)], slot->running_clients,
                                 atomic_load(&slot->buffers));
        }
    }
    OSStatus status = copy_string(buffer, lines);
    CFRelease(lines);
    return status;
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
        return read_stream_ids(buffer, object.device, scope, qualifier);
    case published:
        return read_device_ids(buffer, qualifier);
    case translated:
        return translate_uid(buffer, qualifier);
    case related: {
        AudioObjectID id = device_id(object.device);
        return copy_items(buffer, &id, 1, sizeof(id));
    }
    case streams:
        return read_stream_ids(buffer, object.device, scope, qualifier);
    case empty_list:
        return copy_items(buffer, NULL, 0, sizeof(AudioObjectID));
    case device_name:
        return copy_string(buffer, shape_of(object.device)->device_name);
    case device_uid:
        return copy_string(buffer, shape_of(object.device)->uid);
    case model_uid:
        return copy_string(buffer, shape_of(object.device)->model_uid);
    case alive:
        return copy_uint(buffer, is_alive(object.device));
    case running:
        return copy_uint(buffer, object.device.slot->running_clients != 0);
    case nominal_rate: {
        Float64 rate = rates[rate_index(object.device)];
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
        bool int24 = property->selector == kAudioStreamPropertyPhysicalFormat &&
                     shape_of(object.device)->packed_int24;
        AudioStreamBasicDescription format = stream_format(object.stream,
                                                          rates[rate_index(object.device)], int24);
        return copy_scalar(buffer, &format, sizeof(format));
    }
    case available_formats:
        return read_formats(buffer, object,
                            property->selector == kAudioStreamPropertyAvailablePhysicalFormats &&
                            shape_of(object.device)->packed_int24);
    case custom_info: {
        const AudioServerPlugInCustomPropertyInfo info = {
            interface_command, kAudioServerPlugInCustomPropertyDataTypeCFString,
            kAudioServerPlugInCustomPropertyDataTypeNone,
        };
        return copy_items(buffer, &info, 1, sizeof(info));
    }
    case device_command:
        return read_device_status(buffer);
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
    pthread_mutex_lock(&state_lock);
    OSStatus status = find_property(driver, id, address, &object, &property);
    if (status == kAudioHardwareNoError) {
        status = check_qualifier(property->value, qualifier);
    }
    if (status == kAudioHardwareNoError) {
        status = read_property_value(buffer, object, property, scope_bit(address->mScope), qualifier);
    }
    pthread_mutex_unlock(&state_lock);
    return status;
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

static void notify_device(AudioObjectID id, AudioObjectPropertySelector selector)
{
    const AudioObjectPropertyAddress address = {
        selector, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain,
    };
    host->PropertiesChanged(host, id, 1, &address);
}

static void notify_devices(void)
{
    const AudioObjectPropertyAddress addresses[] = {
        {kAudioPlugInPropertyDeviceList, kAudioObjectPropertyScopeGlobal,
         kAudioObjectPropertyElementMain},
        {kAudioObjectPropertyOwnedObjects, kAudioObjectPropertyScopeGlobal,
         kAudioObjectPropertyElementMain},
        {interface_command, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain},
    };
    host->PropertiesChanged(host, kAudioObjectPlugInObject, COUNT(addresses), addresses);
}

static bool publish_device(DeviceSlot *slot)
{
    if (atomic_load(&slot->state) != 0 || next_device_id > UINT32_MAX - (objects_per_device - 1)) {
        return false;
    }
    atomic_store(&slot->buffers, 0);
    pthread_mutex_lock(&state_lock);
    atomic_store(&slot->state, (next_device_id << 32) | alive_bit | start_rate_index);
    next_device_id += objects_per_device;
    pthread_mutex_unlock(&state_lock);
    return true;
}

static bool unpublish_device(DeviceSlot *slot)
{
    pthread_mutex_lock(&state_lock);
    Device view = {slot, atomic_load(&slot->state)};
    if (!is_alive(view)) {
        pthread_mutex_unlock(&state_lock);
        return false;
    }
    atomic_store(&slot->state, view.state & ~(UInt64)alive_bit);
    pthread_mutex_unlock(&state_lock);

    notify_device(device_id(view), kAudioDevicePropertyDeviceIsAlive);

    pthread_mutex_lock(&state_lock);
    atomic_store(&slot->state, 0);
    if (slot->running_clients != 0) {
        atomic_fetch_add(&slot->seed, 1);
    }
    slot->running_clients = 0;
    slot->pending_change = 0;
    Client *client = slot->clients;
    slot->clients = NULL;
    pthread_mutex_unlock(&state_lock);
    while (client) {
        Client *next = client->next;
        free_client(client);
        client = next;
    }
    return true;
}

typedef struct {
    size_t index;
    bool add;
} Command;

static void change_devices(void *context)
{
    Command command = *(Command *)context;
    free(context);
    bool changed = false;
    if (command.add) {
        changed = publish_device(&devices[command.index]);
    } else if (command.index < COUNT(devices)) {
        changed = unpublish_device(&devices[command.index]);
    } else {
        for (size_t i = 0; i < COUNT(devices); ++i) {
            changed |= unpublish_device(&devices[i]);
        }
    }
    if (changed) {
        notify_devices();
    }
}

static OSStatus set_device_command(UInt32 size, const void *data)
{
    CFStringRef text;
    if (size != sizeof(text)) {
        return kAudioHardwareBadPropertySizeError;
    }
    memcpy(&text, data, sizeof(text));
    char line[64];
    if (!text || CFGetTypeID(text) != CFStringGetTypeID() ||
        !CFStringGetCString(text, line, sizeof(line), kCFStringEncodingASCII) ||
        CFStringGetLength(text) != (CFIndex)strlen(line)) {
        return kAudioHardwareIllegalOperationError;
    }

    bool add = strncmp(line, "add ", 4) == 0;
    bool remove = strncmp(line, "remove ", 7) == 0;
    if (!add && !remove) {
        return kAudioHardwareIllegalOperationError;
    }
    const char *name = line + (add ? 4 : 7);
    size_t index = 0;
    while (index < COUNT(shapes) && strcmp(name, shapes[index].name) != 0) {
        ++index;
    }
    if (index == COUNT(shapes) && !(remove && strcmp(name, "all") == 0)) {
        return kAudioHardwareIllegalOperationError;
    }
    Command *command = malloc(sizeof(*command));
    if (!command) {
        return kAudioHardwareUnspecifiedError;
    }
    *command = (Command){index, add};
    dispatch_async_f(changes, command, change_devices);
    return kAudioHardwareNoError;
}

static OSStatus prepare_rate(Object object, const Property *property, UInt32 size,
                             const void *data, UInt64 *action)
{
    if (!is_alive(object.device)) {
        return kAudioHardwareBadObjectError;
    }
    int rate;
    if (property->setter == set_rate) {
        Float64 requested;
        if (size != sizeof(requested)) {
            return kAudioHardwareBadPropertySizeError;
        }
        memcpy(&requested, data, sizeof(requested));
        rate = index_of_rate(requested);
        if (rate < 0) {
            return kAudioHardwareIllegalOperationError;
        }
    } else {
        AudioStreamBasicDescription format;
        if (size != sizeof(format)) {
            return kAudioHardwareBadPropertySizeError;
        }
        memcpy(&format, data, sizeof(format));
        rate = index_of_rate(format.mSampleRate);
        bool physical = property->selector == kAudioStreamPropertyPhysicalFormat;
        if (rate < 0 || !supports_format(object, format, physical, (unsigned)rate)) {
            return kAudioDeviceUnsupportedFormatError;
        }
    }
    DeviceSlot *slot = object.device.slot;
    if (slot->pending_change != 0) {
        return kAudioHardwareNotReadyError;
    }
    if ((unsigned)rate != rate_index(object.device)) {
        *action = ++next_change;
        slot->pending_change = *action;
        slot->pending_rate = (unsigned)rate;
    }
    return kAudioHardwareNoError;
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
    UInt64 action = 0;
    pthread_mutex_lock(&state_lock);
    OSStatus status = find_property(driver, id, address, &object, &property);
    if (status == kAudioHardwareNoError) {
        if (property->setter == read_only) {
            status = kAudioHardwareIllegalOperationError;
        } else if (qualifier_size != 0) {
            status = kAudioHardwareBadPropertySizeError;
        } else if (property->setter == set_command) {
            status = set_device_command(size, data);
        } else {
            status = prepare_rate(object, property, size, data, &action);
        }
    }
    pthread_mutex_unlock(&state_lock);

    if (status == kAudioHardwareNoError && action != 0) {
        // The host can call back before the request returns.
        AudioObjectID target = device_id(object.device);
        status = host->RequestDeviceConfigurationChange(host, target, action, NULL);
        if (status != kAudioHardwareNoError) {
            pthread_mutex_lock(&state_lock);
            Device view = find_device(target);
            if (view.slot && view.slot->pending_change == action) {
                view.slot->pending_change = 0;
            }
            pthread_mutex_unlock(&state_lock);
        }
    }
    return status;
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
    changes = dispatch_queue_create("audio.moss.test-interface.changes", DISPATCH_QUEUE_SERIAL);
    if (!changes) {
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
    return live_device(driver, id).slot ? kAudioHardwareUnsupportedOperationError :
                                         kAudioHardwareBadObjectError;
}

static Client **client_link(DeviceSlot *slot, UInt32 client_id)
{
    Client **link = &slot->clients;
    while (*link && (*link)->info.mClientID != client_id) {
        link = &(*link)->next;
    }
    return link;
}

static OSStatus STDMETHODCALLTYPE add_client(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                              const AudioServerPlugInClientInfo *info)
{
    pthread_mutex_lock(&state_lock);
    Device view = live_device(driver, id);
    OSStatus status = kAudioHardwareBadObjectError;
    if (view.slot) {
        Client **link = client_link(view.slot, info->mClientID);
        if (*link) {
            status = kAudioHardwareIllegalOperationError;
        } else {
            Client *client = malloc(sizeof(*client));
            status = kAudioHardwareUnspecifiedError;
            if (client) {
                *client = (Client){.info = *info};
                if (client->info.mBundleID) {
                    CFRetain(client->info.mBundleID);
                }
                *link = client;
                status = kAudioHardwareNoError;
            }
        }
    }
    pthread_mutex_unlock(&state_lock);
    return status;
}

static bool end_client_io(DeviceSlot *slot)
{
    if (--slot->running_clients != 0) {
        return false;
    }
    atomic_fetch_add(&slot->seed, 1);
    return true;
}

static void notify_running(void *context)
{
    AudioObjectID id = (AudioObjectID)(uintptr_t)context;
    if (is_alive(find_device(id))) {
        notify_device(id, kAudioDevicePropertyDeviceIsRunning);
    }
}

static OSStatus STDMETHODCALLTYPE remove_client(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                                 const AudioServerPlugInClientInfo *info)
{
    pthread_mutex_lock(&state_lock);
    Device view = valid_driver(driver) ? find_device(id) : (Device){0};
    if (!view.slot) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareBadObjectError;
    }
    Client **link = client_link(view.slot, info->mClientID);
    Client *client = *link;
    bool stopped = false;
    if (client) {
        *link = client->next;
        stopped = client->starts != 0 && end_client_io(view.slot);
    }
    pthread_mutex_unlock(&state_lock);
    free_client(client);
    if (stopped) {
        dispatch_async_f(changes, (void *)(uintptr_t)id, notify_running);
    }
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE start_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                            UInt32 client_id)
{
    pthread_mutex_lock(&state_lock);
    Device view = live_device(driver, id);
    if (!view.slot) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareBadObjectError;
    }
    Client *client = *client_link(view.slot, client_id);
    if (!client || client->starts == UINT32_MAX) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareIllegalOperationError;
    }
    bool started = false;
    if (client->starts++ == 0) {
        started = view.slot->running_clients++ == 0;
        if (started) {
            start_clock(view.slot);
        }
    }
    pthread_mutex_unlock(&state_lock);
    if (started) {
        dispatch_async_f(changes, (void *)(uintptr_t)id, notify_running);
    }
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE stop_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                           UInt32 client_id)
{
    pthread_mutex_lock(&state_lock);
    Device view = valid_driver(driver) ? find_device(id) : (Device){0};
    if (!view.slot) {
        pthread_mutex_unlock(&state_lock);
        return kAudioHardwareBadObjectError;
    }
    Client *client = *client_link(view.slot, client_id);
    bool stopped = client && client->starts != 0 && --client->starts == 0 && end_client_io(view.slot);
    pthread_mutex_unlock(&state_lock);
    if (stopped) {
        dispatch_async_f(changes, (void *)(uintptr_t)id, notify_running);
    }
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE get_zero_timestamp(AudioServerPlugInDriverRef driver,
                                                      AudioObjectID id, UInt32 client_id,
                                                      Float64 *sample_time, UInt64 *host_time,
                                                      UInt64 *seed)
{
    (void)client_id;
    Device view = live_device(driver, id);
    DeviceSlot *slot = view.slot;
    if (!slot) {
        return kAudioHardwareBadObjectError;
    }
    // An even seed means there is no active timeline.
    UInt64 generation = atomic_load(&slot->seed);
    UInt64 anchor = atomic_load(&slot->anchor);
    UInt32 rate = rates[rate_index(view)];
    UInt64 now = mach_absolute_time();
    UInt64 current = atomic_load(&slot->state);
    if ((current >> 32) != id || (current & alive_bit) == 0) {
        return kAudioHardwareBadObjectError;
    }
    if ((generation & 1) == 0 || view.state != current ||
        generation != atomic_load(&slot->seed) || now < anchor) {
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

static OSStatus STDMETHODCALLTYPE io_boundary(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                               UInt32 client_id, UInt32 operation, UInt32 frames,
                                               const AudioServerPlugInIOCycleInfo *cycle)
{
    (void)client_id;
    (void)operation;
    (void)frames;
    (void)cycle;
    return live_device(driver, id).slot ? kAudioHardwareNoError : kAudioHardwareBadObjectError;
}

static void fill_input(unsigned char *bytes, UInt32 frames, Stream stream_info,
                       Float64 sample_time, UInt32 rate, bool int24)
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
            Float64 sample = 0.25 * sin(angle_per_hz * frequency);
            if (int24) {
                UInt32 bits = (UInt32)(SInt32)(sample * 8388608.0);
                *bytes++ = (unsigned char)bits;
                *bytes++ = (unsigned char)(bits >> 8);
                *bytes++ = (unsigned char)(bits >> 16);
            } else {
                Float32 value = (Float32)sample;
                memcpy(bytes, &value, sizeof(value));
                bytes += sizeof(value);
            }
        }
        if (++phase == (SInt32)period) {
            phase = 0;
        }
    }
}

static OSStatus read_input(Device view, Stream layout, unsigned member, UInt32 frames,
                           const AudioServerPlugInIOCycleInfo *cycle,
                           void *main_buffer, void *secondary_buffer)
{
    (void)secondary_buffer;
    if (frames != 0 && (!main_buffer || !isfinite(cycle->mInputTime.mSampleTime))) {
        return kAudioHardwareIllegalOperationError;
    }
    if (member == 1) {
        atomic_fetch_add_explicit(&view.slot->buffers, 1, memory_order_relaxed);
    }
    if (frames != 0) {
        fill_input(main_buffer, frames, layout, cycle->mInputTime.mSampleTime,
                   rates[rate_index(view)], shape_of(view)->packed_int24);
    }
    return kAudioHardwareNoError;
}

typedef struct {
    UInt32 id;
    bool input;
    bool in_place;
    OSStatus (*run)(Device, Stream, unsigned, UInt32, const AudioServerPlugInIOCycleInfo *,
                    void *, void *);
} IOOperation;

// The host handles conversion between the native and canonical formats.
static const IOOperation io_operations[] = {
    {kAudioServerPlugInIOOperationReadInput, true, true, read_input},
    {kAudioServerPlugInIOOperationWriteMix, false, true, NULL},
};

static const IOOperation *find_operation(UInt32 operation)
{
    for (size_t i = 0; i < COUNT(io_operations); ++i) {
        if (io_operations[i].id == operation) {
            return &io_operations[i];
        }
    }
    return NULL;
}

static OSStatus STDMETHODCALLTYPE will_do_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                              UInt32 client_id, UInt32 operation, Boolean *will_do,
                                              Boolean *in_place)
{
    (void)client_id;
    Device view = live_device(driver, id);
    if (!view.slot) {
        return kAudioHardwareBadObjectError;
    }
    const IOOperation *entry = find_operation(operation);
    Stream layout;
    *will_do = entry && find_stream(shape_of(view), rate_index(view),
                                    entry->input ? 1 : input_slots + 1, &layout);
    *in_place = *will_do && entry->in_place;
    return kAudioHardwareNoError;
}

static OSStatus STDMETHODCALLTYPE do_io(AudioServerPlugInDriverRef driver, AudioObjectID id,
                                         AudioObjectID stream_object_id, UInt32 client_id,
                                         UInt32 operation, UInt32 frames,
                                         const AudioServerPlugInIOCycleInfo *cycle,
                                         void *main_buffer, void *secondary_buffer)
{
    (void)client_id;
    Device view = live_device(driver, id);
    if (!view.slot || stream_object_id <= id) {
        return kAudioHardwareBadObjectError;
    }
    unsigned member = stream_object_id - id;
    Stream layout;
    if (!find_stream(shape_of(view), rate_index(view), member, &layout)) {
        return kAudioHardwareBadObjectError;
    }
    const IOOperation *entry = find_operation(operation);
    if (!entry || entry->input != layout.input) {
        return kAudioHardwareUnsupportedOperationError;
    }
    return entry->run ? entry->run(view, layout, member, frames, cycle, main_buffer, secondary_buffer) :
                        kAudioHardwareNoError;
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
