//! The shapes of the virtual interface, for the driver and for the command.
#ifndef MOSS_TEST_INTERFACE_SHAPES_H
#define MOSS_TEST_INTERFACE_SHAPES_H

#include <CoreFoundation/CoreFoundation.h>
#include <stdbool.h>
#include <string.h>

#define COUNT(array) (sizeof(array) / sizeof((array)[0]))
#define TEST_BUNDLE_ID "audio.moss.test-interface"
#define TEST_UID_PREFIX "moss-test:"

enum {
    interface_command = 'mtif',
    start_rate_index = 1,
    input_slots = 6,
    output_channels = 2,
};

typedef struct {
    const char *name;
    CFStringRef uid;
    CFStringRef device_name;
    CFStringRef model_uid;
    bool packed_int24;
    UInt32 inputs[3][input_slots];
} Shape;

#define SHAPE(name_, integer_, low_, middle_, high_) \
    {name_, CFSTR(TEST_UID_PREFIX name_), CFSTR("Test Interface " name_), \
     CFSTR(TEST_BUNDLE_ID "." name_), integer_, {low_, middle_, high_}}

#define STEREO {2}
#define SIX_PAIRS {2, 2, 2, 2, 2, 2}
#define FOUR_PAIRS {2, 2, 2, 2}
#define THREE_PAIRS {2, 2, 2}
#define TWO_AND_TWELVE {2, 12}
#define EIGHT_AND_TEN {8, 10}
#define FOUR_MONO {1, 1, 1, 1}

static const Shape shapes[] = {
    SHAPE("stereo", false, STEREO, STEREO, STEREO),
    SHAPE("six-pairs", true, SIX_PAIRS, SIX_PAIRS, SIX_PAIRS),
    SHAPE("two-and-twelve", true, TWO_AND_TWELVE, TWO_AND_TWELVE, TWO_AND_TWELVE),
    SHAPE("eight-and-ten", true, EIGHT_AND_TEN, EIGHT_AND_TEN, EIGHT_AND_TEN),
    SHAPE("four-mono", true, FOUR_MONO, FOUR_MONO, FOUR_MONO),
    SHAPE("fewer-pairs", true, SIX_PAIRS, FOUR_PAIRS, THREE_PAIRS),
    SHAPE("fewer-channels", true, {12}, {8}, {6}),
};

#undef SHAPE
#undef STEREO
#undef SIX_PAIRS
#undef FOUR_PAIRS
#undef THREE_PAIRS
#undef TWO_AND_TWELVE
#undef EIGHT_AND_TEN
#undef FOUR_MONO

static const UInt32 rates[] = {44100, 48000, 88200, 96000, 176400, 192000};

static inline size_t shape_index(const char *name)
{
    for (size_t i = 0; i < COUNT(shapes); ++i) {
        if (strcmp(shapes[i].name, name) == 0) {
            return i;
        }
    }
    return COUNT(shapes);
}

static inline const UInt32 *input_layout(const Shape *shape, unsigned rate_index)
{
    return shape->inputs[rate_index / 2];
}

#endif
