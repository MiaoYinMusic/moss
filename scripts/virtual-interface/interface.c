//! Plugs the virtual interface in and out, and compares what Core Audio reports with its shape.
#include <CoreAudio/AudioHardware.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include "shapes.h"

enum { wait_seconds = 10 };

typedef struct {
    AudioObjectID id[COUNT(shapes)];
} Devices;

static AudioObjectPropertyAddress address_of(AudioObjectPropertySelector selector,
                                              AudioObjectPropertyScope scope)
{
    return (AudioObjectPropertyAddress){selector, scope, kAudioObjectPropertyElementMain};
}

static OSStatus read_value(AudioObjectID id, AudioObjectPropertySelector selector,
                           AudioObjectPropertyScope scope, UInt32 size, void *data)
{
    AudioObjectPropertyAddress address = address_of(selector, scope);
    UInt32 received = size;
    OSStatus status = AudioObjectGetPropertyData(id, &address, 0, NULL, &received, data);
    return status == 0 && received != size ? kAudioHardwareBadPropertySizeError : status;
}

static OSStatus read_list(AudioObjectID id, AudioObjectPropertySelector selector,
                          AudioObjectPropertyScope scope, UInt32 *size, void **data)
{
    AudioObjectPropertyAddress address = address_of(selector, scope);
    *data = NULL;
    OSStatus status = AudioObjectGetPropertyDataSize(id, &address, 0, NULL, size);
    if (status != 0 || *size == 0) {
        return status;
    }
    void *items = malloc(*size);
    if (!items) {
        return kAudioHardwareUnspecifiedError;
    }
    status = AudioObjectGetPropertyData(id, &address, 0, NULL, size, items);
    if (status != 0) {
        free(items);
    } else {
        *data = items;
    }
    return status;
}

static int audio_error(const char *message, OSStatus status)
{
    fprintf(stderr, "%s (Core Audio status %d).\n", message, (int)status);
    return 1;
}

static OSStatus find_plugin(AudioObjectID *plugin)
{
    AudioObjectPropertyAddress address = address_of(kAudioHardwarePropertyTranslateBundleIDToPlugIn,
                                                    kAudioObjectPropertyScopeGlobal);
    CFStringRef bundle = CFSTR(TEST_BUNDLE_ID);
    UInt32 size = sizeof(*plugin);
    OSStatus status = AudioObjectGetPropertyData(kAudioObjectSystemObject, &address,
                                                 sizeof(bundle), &bundle, &size, plugin);
    return status == 0 && size != sizeof(*plugin) ? kAudioHardwareBadPropertySizeError : status;
}

static OSStatus read_devices(Devices *devices)
{
    *devices = (Devices){0};
    UInt32 size;
    void *data;
    OSStatus status = read_list(kAudioObjectSystemObject, kAudioHardwarePropertyDevices,
                                kAudioObjectPropertyScopeGlobal, &size, &data);
    if (status != 0) {
        return status;
    }
    if (size % sizeof(AudioObjectID) != 0) {
        free(data);
        return kAudioHardwareBadPropertySizeError;
    }
    const AudioObjectID *ids = data;
    for (size_t i = 0; i < size / sizeof(ids[0]); ++i) {
        CFStringRef uid = NULL;
        if (read_value(ids[i], kAudioDevicePropertyDeviceUID, kAudioObjectPropertyScopeGlobal,
                       sizeof(uid), &uid) != 0 || !uid) {
            // A device can disappear after Core Audio lists it.
            continue;
        }
        if (CFStringHasPrefix(uid, CFSTR(TEST_UID_PREFIX))) {
            size_t index = 0;
            while (index < COUNT(shapes) && !CFEqual(uid, shapes[index].uid)) {
                ++index;
            }
            if (index == COUNT(shapes) || devices->id[index] != kAudioObjectUnknown) {
                char name[128] = "(unreadable UID)";
                CFStringGetCString(uid, name, sizeof(name), kCFStringEncodingUTF8);
                fprintf(stderr, "Unexpected or duplicate device %s.\n", name);
                CFRelease(uid);
                free(data);
                return kAudioHardwareIllegalOperationError;
            }
            devices->id[index] = ids[i];
        }
        CFRelease(uid);
    }
    free(data);
    return kAudioHardwareNoError;
}

static void print_shapes(void)
{
    for (size_t i = 0; i < COUNT(shapes); ++i) {
        for (unsigned rate = 0; rate < COUNT(rates); ++rate) {
            const UInt32 *layout = input_layout(&shapes[i], rate);
            printf("%s %u ", shapes[i].name, rates[rate]);
            for (unsigned stream = 0; stream < input_slots && layout[stream] != 0; ++stream) {
                printf("%s%u", stream ? "," : "", layout[stream]);
            }
            putchar('\n');
        }
    }
}

typedef struct {
    unsigned rate;
    unsigned clients;
    unsigned long long buffers;
} DriverStatus;

static OSStatus read_driver_status(AudioObjectID plugin, DriverStatus *entries)
{
    CFStringRef value = NULL;
    OSStatus status = read_value(plugin, interface_command, kAudioObjectPropertyScopeGlobal,
                            sizeof(value), &value);
    if (status != 0 || !value) {
        return status ? status : kAudioHardwareUnspecifiedError;
    }

    char lines[COUNT(shapes) * 80 + 1];
    bool valid = CFStringGetCString(value, lines, sizeof(lines), kCFStringEncodingASCII);
    CFRelease(value);
    if (!valid) {
        return kAudioHardwareIllegalOperationError;
    }

    char *next;
    for (char *line = strtok_r(lines, "\n", &next); line; line = strtok_r(NULL, "\n", &next)) {
        char name[32];
        char extra;
        DriverStatus entry;
        if (sscanf(line, "%31s %u %u %llu %c", name, &entry.rate, &entry.clients,
                   &entry.buffers, &extra) != 4) {
            return kAudioHardwareIllegalOperationError;
        }
        size_t index = shape_index(name);
        if (index == COUNT(shapes) || entries[index].rate != 0 || entry.rate == 0) {
            return kAudioHardwareIllegalOperationError;
        }
        entries[index] = entry;
    }
    return kAudioHardwareNoError;
}

static OSStatus device_rate(AudioObjectID id, Float64 *rate)
{
    return read_value(id, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal,
                      sizeof(*rate), rate);
}

static int list_devices(AudioObjectID plugin)
{
    DriverStatus entries[COUNT(shapes)] = {0};
    OSStatus status = read_driver_status(plugin, entries);
    if (status != 0) {
        return audio_error("Could not read device status from the driver", status);
    }
    Devices devices;
    status = read_devices(&devices);
    if (status != 0) {
        return audio_error("Could not list Core Audio devices", status);
    }

    bool agree = true;
    for (size_t i = 0; i < COUNT(shapes); ++i) {
        DriverStatus entry = entries[i];
        if (entry.rate == 0 && devices.id[i] == kAudioObjectUnknown) {
            continue;
        }
        if (entry.rate != 0) {
            printf("%s %u %u %llu", shapes[i].name, entry.rate, entry.clients, entry.buffers);
        } else {
            printf("(missing from driver)");
        }
        printf(" | ");
        Float64 rate = 0;
        if (devices.id[i] == kAudioObjectUnknown) {
            puts("(missing from Core Audio)");
        } else {
            status = device_rate(devices.id[i], &rate);
            if (status != 0) {
                printf("%s (rate read failed, status %d)\n", shapes[i].name, (int)status);
            } else {
                printf("%s %.17g\n", shapes[i].name, rate);
            }
        }
        agree &= entry.rate != 0 && rate == entry.rate;
    }
    if (!agree) {
        fputs("The driver and Core Audio lists differ.\n", stderr);
    }
    return agree ? 0 : 1;
}

static double now(void)
{
    struct timespec time;
    clock_gettime(CLOCK_MONOTONIC, &time);
    return (double)time.tv_sec + (double)time.tv_nsec / 1e9;
}

static bool poll_again(double deadline)
{
    if (deadline - now() < 0.020) {
        return false;
    }
    const struct timespec pause = {.tv_nsec = 20000000};
    nanosleep(&pause, NULL);
    return now() < deadline;
}

static int change_devices(AudioObjectID plugin, const char *command, const char *name, size_t index)
{
    CFStringRef value = CFStringCreateWithFormat(kCFAllocatorDefault, NULL, CFSTR("%s %s"),
                                                 command, name);
    if (!value) {
        fputs("Could not make the device command.\n", stderr);
        return 1;
    }
    AudioObjectPropertyAddress address = address_of(interface_command, kAudioObjectPropertyScopeGlobal);
    OSStatus status = AudioObjectSetPropertyData(plugin, &address, 0, NULL, sizeof(value), &value);
    CFRelease(value);
    if (status != 0) {
        return audio_error("Could not send the device command", status);
    }

    bool add = strcmp(command, "add") == 0;
    double deadline = now() + wait_seconds;
    do {
        Devices devices;
        status = read_devices(&devices);
        if (status == 0) {
            bool found = false;
            if (index < COUNT(shapes)) {
                found = devices.id[index] != kAudioObjectUnknown;
            } else {
                for (size_t i = 0; i < COUNT(shapes); ++i) {
                    found |= devices.id[i] != kAudioObjectUnknown;
                }
            }
            if (found == add) {
                return 0;
            }
        }
    } while (poll_again(deadline));

    if (status != 0) {
        return audio_error("Could not list Core Audio devices while waiting", status);
    }
    fprintf(stderr, "Timed out waiting to %s %s.\n", command, name);
    return 1;
}

static OSStatus change_rate(AudioObjectID id, Float64 rate)
{
    AudioObjectPropertyAddress address = address_of(kAudioDevicePropertyNominalSampleRate,
                                                    kAudioObjectPropertyScopeGlobal);
    OSStatus status = AudioObjectSetPropertyData(id, &address, 0, NULL, sizeof(rate), &rate);
    if (status != 0) {
        return status;
    }
    double deadline = now() + wait_seconds;
    do {
        Float64 current;
        status = device_rate(id, &current);
        if (status != 0 || current == rate) {
            return status;
        }
    } while (poll_again(deadline));
    return kAudioHardwareNotReadyError;
}

/// The output that is chosen in the system settings.
static OSStatus choose_output(AudioObjectID id)
{
    AudioObjectPropertyAddress address = address_of(kAudioHardwarePropertyDefaultOutputDevice,
                                                    kAudioObjectPropertyScopeGlobal);
    return AudioObjectSetPropertyData(kAudioObjectSystemObject, &address, 0, NULL, sizeof(id), &id);
}

static bool format_matches(AudioStreamBasicDescription format, UInt32 rate, UInt32 channels, bool int24)
{
    UInt32 flags = kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked |
                   (int24 ? kAudioFormatFlagIsSignedInteger : kAudioFormatFlagIsFloat);
    UInt32 bytes = channels * (int24 ? 3 : 4);
    return format.mSampleRate == rate && format.mFormatID == kAudioFormatLinearPCM &&
           format.mFormatFlags == flags && format.mBytesPerPacket == bytes &&
           format.mFramesPerPacket == 1 && format.mBytesPerFrame == bytes &&
           format.mChannelsPerFrame == channels && format.mBitsPerChannel == (int24 ? 24u : 32u) &&
           format.mReserved == 0;
}

static bool check_formats(AudioObjectID id, const Shape *shape, unsigned rate, unsigned stream,
                          bool input, bool physical)
{
    bool int24 = physical && shape->packed_int24;
    UInt32 channels = input ? input_layout(shape, rate)[stream] : output_channels;
    AudioStreamBasicDescription format;
    AudioObjectPropertySelector selector = physical ? kAudioStreamPropertyPhysicalFormat :
                                                       kAudioStreamPropertyVirtualFormat;
    OSStatus status = read_value(id, selector, kAudioObjectPropertyScopeGlobal, sizeof(format), &format);
    if (status != 0 || !format_matches(format, rates[rate], channels, int24)) {
        return false;
    }

    selector = physical ? kAudioStreamPropertyAvailablePhysicalFormats :
                          kAudioStreamPropertyAvailableVirtualFormats;
    UInt32 size;
    void *data;
    status = read_list(id, selector, kAudioObjectPropertyScopeGlobal, &size, &data);
    if (status != 0) {
        return false;
    }
    const AudioStreamRangedDescription *formats = data;
    unsigned seen = 0;
    unsigned expected = 0;
    bool valid = size % sizeof(formats[0]) == 0;
    for (unsigned i = 0; i < COUNT(rates); ++i) {
        channels = input ? input_layout(shape, i)[stream] : output_channels;
        if (channels == 0) {
            continue;
        }
        ++expected;
        for (size_t j = 0; j < size / sizeof(formats[0]); ++j) {
            const AudioStreamRangedDescription *item = &formats[j];
            if (item->mSampleRateRange.mMinimum == rates[i] &&
                item->mSampleRateRange.mMaximum == rates[i] &&
                format_matches(item->mFormat, rates[i], channels, int24)) {
                ++seen;
                break;
            }
        }
    }
    valid &= seen == expected && size / sizeof(formats[0]) == expected;
    free(data);
    return valid;
}

static bool check_buffer_list(AudioObjectID id, AudioObjectPropertyScope scope,
                              const UInt32 *channels, unsigned count, const char *direction)
{
    UInt32 size;
    void *data;
    OSStatus status = read_list(id, kAudioDevicePropertyStreamConfiguration, scope, &size, &data);
    if (status != 0) {
        printf(" %s stream configuration read failed (%d)", direction, (int)status);
        return false;
    }
    const AudioBufferList *buffers = data;
    const size_t header = offsetof(AudioBufferList, mBuffers);
    bool right = size == header + count * sizeof(AudioBuffer) && buffers->mNumberBuffers == count;
    if (!right) {
        printf(" %s buffer list differs (expected %u buffers)", direction, count);
    } else {
        const AudioBuffer *items = (const AudioBuffer *)((const char *)data + header);
        for (unsigned i = 0; i < count; ++i) {
            if (items[i].mNumberChannels != channels[i]) {
                printf(" %s buffer %u has %u channels, expected %u", direction, i + 1,
                       items[i].mNumberChannels, channels[i]);
                right = false;
            }
        }
    }
    free(data);
    return right;
}

static bool check_direction(AudioObjectID id, const Shape *shape, unsigned rate, bool input)
{
    AudioObjectPropertyScope scope = input ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput;
    const UInt32 output[] = {output_channels};
    const UInt32 *channels = input ? input_layout(shape, rate) : output;
    unsigned count = 1;
    if (input) {
        count = 0;
        while (count < input_slots && channels[count] != 0) {
            ++count;
        }
    }

    const char *direction = input ? "input" : "output";
    bool right = check_buffer_list(id, scope, channels, count, direction);
    UInt32 size;
    void *data;
    OSStatus status = read_list(id, kAudioDevicePropertyStreams, scope, &size, &data);
    if (status != 0) {
        printf(" %s stream list read failed (%d)", direction, (int)status);
        return false;
    }
    if (size != count * sizeof(AudioObjectID)) {
        printf(" expected %u %s streams, got %zu", count, direction, size / sizeof(AudioObjectID));
        free(data);
        return false;
    }

    const AudioObjectID *ids = data;
    UInt32 first = 1;
    for (unsigned i = 0; i < count; ++i) {
        UInt32 actual;
        status = read_value(ids[i], kAudioStreamPropertyStartingChannel, kAudioObjectPropertyScopeGlobal,
                            sizeof(actual), &actual);
        if (status != 0 || actual != first) {
            printf(" %s stream %u starting channel differs (expected %u)", direction, i + 1, first);
            right = false;
        }
        if (!check_formats(ids[i], shape, rate, i, input, false)) {
            printf(" %s stream %u virtual formats differ", direction, i + 1);
            right = false;
        }
        if (!check_formats(ids[i], shape, rate, i, input, true)) {
            printf(" %s stream %u physical formats differ", direction, i + 1);
            right = false;
        }
        first += channels[i];
    }
    free(data);
    return right;
}

static int check_device(AudioObjectID id, const Shape *shape)
{
    Float64 original_rate;
    OSStatus status = device_rate(id, &original_rate);
    if (status != 0) {
        return audio_error("Could not read the original nominal rate", status);
    }
    bool right = true;
    for (unsigned rate = 0; rate < COUNT(rates); ++rate) {
        printf("%s %u", shape->name, rates[rate]);
        status = change_rate(id, rates[rate]);
        if (status != 0) {
            printf(" nominal rate failed (%d)\n", (int)status);
            right = false;
            continue;
        }
        bool good = check_direction(id, shape, rate, true);
        good &= check_direction(id, shape, rate, false);
        puts(good ? " ok" : " failed");
        right &= good;
    }

    status = change_rate(id, original_rate);
    if (status != 0) {
        return audio_error("Could not restore the original nominal rate", status);
    }
    return right ? 0 : 1;
}

static int usage(void)
{
    fputs("Usage: interface shapes | list | add NAME | remove NAME|all | rate NAME HZ | check NAME |\n"
          "                 output NAME [NAME MILLISECONDS]\n",
          stderr);
    return 2;
}

int main(int argc, char **argv)
{
    if (argc < 2) {
        return usage();
    }
    AudioObjectID plugin = kAudioObjectUnknown;
    OSStatus status = find_plugin(&plugin);
    if (status != 0) {
        return audio_error("Could not look up the test interface driver", status);
    }
    if (plugin == kAudioObjectUnknown) {
        fputs("The test interface driver is not loaded.\n", stderr);
        return 3;
    }

    const char *command = argv[1];
    if (argc == 2 && strcmp(command, "shapes") == 0) {
        print_shapes();
        return 0;
    }
    if (argc == 2 && strcmp(command, "list") == 0) {
        return list_devices(plugin);
    }
    if (argc < 3) {
        return usage();
    }
    const char *name = argv[2];
    size_t index = shape_index(name);
    if (argc == 3 && strcmp(command, "remove") == 0 && strcmp(name, "all") == 0) {
        return change_devices(plugin, command, name, index);
    }
    if (index == COUNT(shapes)) {
        fprintf(stderr, "Unknown shape %s.\n", name);
        return 2;
    }
    if (argc == 3 && (strcmp(command, "add") == 0 || strcmp(command, "remove") == 0)) {
        return change_devices(plugin, command, name, index);
    }

    bool check = argc == 3 && strcmp(command, "check") == 0;
    bool rate = argc == 4 && strcmp(command, "rate") == 0;
    bool output = (argc == 3 || argc == 5) && strcmp(command, "output") == 0;
    if (!check && !rate && !output) {
        return usage();
    }
    Devices devices;
    status = read_devices(&devices);
    if (status != 0) {
        return audio_error("Could not list Core Audio devices", status);
    }
    AudioObjectID id = devices.id[index];
    if (id == kAudioObjectUnknown) {
        fprintf(stderr, "The %s device is absent. Add it first.\n", name);
        return 1;
    }
    if (check) {
        return check_device(id, &shapes[index]);
    }
    if (output) {
        size_t other = argc == 5 ? shape_index(argv[3]) : index;
        if (other == COUNT(shapes) || devices.id[other] == kAudioObjectUnknown) {
            fprintf(stderr, "The %s device is absent. Add it first.\n", argv[3]);
            return 1;
        }
        status = choose_output(id);
        if (status == 0 && other != index) {
            usleep((useconds_t)(strtoul(argv[4], NULL, 10) * 1000));
            status = choose_output(devices.id[other]);
        }
        return status == 0 ? 0 : audio_error("Could not choose the output of the system", status);
    }
    char *end;
    double hz = strtod(argv[3], &end);
    if (end == argv[3] || *end != '\0') {
        return usage();
    }
    bool supported = false;
    for (unsigned i = 0; i < COUNT(rates); ++i) {
        supported |= hz == rates[i];
    }
    if (!supported) {
        fprintf(stderr, "%s is not a supported rate.\n", argv[3]);
        return 2;
    }
    status = change_rate(id, hz);
    return status == 0 ? 0 : audio_error("Could not set the nominal rate", status);
}
