// What the example in the guide for agents uses of CLAP 1.2.11, so that
// drive-plugins.py needs no download. Agents get the official headers.
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define CLAP_EXPORT __attribute__((visibility("default")))
#define CLAP_NAME_SIZE 256
#define CLAP_PATH_SIZE 1024
typedef uint32_t clap_id;
#define CLAP_INVALID_ID UINT32_MAX

typedef struct {
   uint32_t major, minor, revision;
} clap_version_t;
#define CLAP_VERSION_INIT {1, 2, 11}
static inline bool clap_version_is_compatible(clap_version_t v) { return v.major >= 1; }

typedef struct clap_plugin clap_plugin_t;
typedef struct clap_host clap_host_t;
typedef struct clap_plugin_factory clap_plugin_factory_t;

// Events
typedef struct {
   uint32_t size, time;
   uint16_t space_id, type;
   uint32_t flags;
} clap_event_header_t;
#define CLAP_CORE_EVENT_SPACE_ID 0
#define CLAP_EVENT_PARAM_VALUE 5
typedef struct {
   clap_event_header_t header;
   clap_id param_id;
   void *cookie;
   int32_t note_id;
   int16_t port_index, channel, key;
   double value;
} clap_event_param_value_t;
typedef struct clap_input_events {
   void *ctx;
   uint32_t (*size)(const struct clap_input_events *);
   const clap_event_header_t *(*get)(const struct clap_input_events *, uint32_t);
} clap_input_events_t;
typedef struct clap_output_events {
   void *ctx;
   bool (*try_push)(const struct clap_output_events *, const clap_event_header_t *);
} clap_output_events_t;

// Sound
typedef struct {
   float **data32;
   double **data64;
   uint32_t channel_count, latency;
   uint64_t constant_mask;
} clap_audio_buffer_t;
typedef int32_t clap_process_status;
#define CLAP_PROCESS_CONTINUE 1
typedef struct {
   int64_t steady_time;
   uint32_t frames_count;
   const void *transport;
   const clap_audio_buffer_t *audio_inputs;
   clap_audio_buffer_t *audio_outputs;
   uint32_t audio_inputs_count, audio_outputs_count;
   const clap_input_events_t *in_events;
   const clap_output_events_t *out_events;
} clap_process_t;

// Plug-in, host and factory
#define CLAP_PLUGIN_FEATURE_AUDIO_EFFECT "audio-effect"
#define CLAP_PLUGIN_FEATURE_UTILITY "utility"
#define CLAP_PLUGIN_FEATURE_STEREO "stereo"
typedef struct {
   clap_version_t clap_version;
   const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
   const char *const *features;
} clap_plugin_descriptor_t;
struct clap_plugin {
   const clap_plugin_descriptor_t *desc;
   void *plugin_data;
   bool (*init)(const clap_plugin_t *);
   void (*destroy)(const clap_plugin_t *);
   bool (*activate)(const clap_plugin_t *, double, uint32_t, uint32_t);
   void (*deactivate)(const clap_plugin_t *);
   bool (*start_processing)(const clap_plugin_t *);
   void (*stop_processing)(const clap_plugin_t *);
   void (*reset)(const clap_plugin_t *);
   clap_process_status (*process)(const clap_plugin_t *, const clap_process_t *);
   const void *(*get_extension)(const clap_plugin_t *, const char *);
   void (*on_main_thread)(const clap_plugin_t *);
};
struct clap_host {
   clap_version_t clap_version;
   void *host_data;
   const char *name, *vendor, *url, *version;
   const void *(*get_extension)(const clap_host_t *, const char *);
   void (*request_restart)(const clap_host_t *);
   void (*request_process)(const clap_host_t *);
   void (*request_callback)(const clap_host_t *);
};
#define CLAP_PLUGIN_FACTORY_ID "clap.plugin-factory"
struct clap_plugin_factory {
   uint32_t (*get_plugin_count)(const clap_plugin_factory_t *);
   const clap_plugin_descriptor_t *(*get_plugin_descriptor)(const clap_plugin_factory_t *, uint32_t);
   const clap_plugin_t *(*create_plugin)(const clap_plugin_factory_t *, const clap_host_t *, const char *);
};
typedef struct {
   clap_version_t clap_version;
   bool (*init)(const char *);
   void (*deinit)(void);
   const void *(*get_factory)(const char *);
} clap_plugin_entry_t;

// Parameters
#define CLAP_EXT_PARAMS "clap.params"
#define CLAP_PARAM_IS_AUTOMATABLE (1 << 5)
#define CLAP_PARAM_RESCAN_VALUES (1 << 0)
typedef struct {
   clap_id id;
   uint32_t flags;
   void *cookie;
   char name[CLAP_NAME_SIZE], module[CLAP_PATH_SIZE];
   double min_value, max_value, default_value;
} clap_param_info_t;
typedef struct {
   uint32_t (*count)(const clap_plugin_t *);
   bool (*get_info)(const clap_plugin_t *, uint32_t, clap_param_info_t *);
   bool (*get_value)(const clap_plugin_t *, clap_id, double *);
   bool (*value_to_text)(const clap_plugin_t *, clap_id, double, char *, uint32_t);
   bool (*text_to_value)(const clap_plugin_t *, clap_id, const char *, double *);
   void (*flush)(const clap_plugin_t *, const clap_input_events_t *, const clap_output_events_t *);
} clap_plugin_params_t;
typedef struct {
   void (*rescan)(const clap_host_t *, uint32_t);
   void (*clear)(const clap_host_t *, clap_id, uint32_t);
   void (*request_flush)(const clap_host_t *);
} clap_host_params_t;

// Settings
#define CLAP_EXT_STATE "clap.state"
typedef struct clap_istream {
   void *ctx;
   int64_t (*read)(const struct clap_istream *, void *, uint64_t);
} clap_istream_t;
typedef struct clap_ostream {
   void *ctx;
   int64_t (*write)(const struct clap_ostream *, const void *, uint64_t);
} clap_ostream_t;
typedef struct {
   bool (*save)(const clap_plugin_t *, const clap_ostream_t *);
   bool (*load)(const clap_plugin_t *, const clap_istream_t *);
} clap_plugin_state_t;

// Ports
#define CLAP_EXT_AUDIO_PORTS "clap.audio-ports"
#define CLAP_AUDIO_PORT_IS_MAIN 1
#define CLAP_PORT_STEREO "stereo"
typedef struct {
   clap_id id;
   char name[CLAP_NAME_SIZE];
   uint32_t flags, channel_count;
   const char *port_type;
   clap_id in_place_pair;
} clap_audio_port_info_t;
typedef struct {
   uint32_t (*count)(const clap_plugin_t *, bool);
   bool (*get)(const clap_plugin_t *, uint32_t, bool, clap_audio_port_info_t *);
} clap_plugin_audio_ports_t;
