// A gain, as a complete CLAP plug-in. Choose ID and NAME before the first build. Keep ID on rebuilds.
#include <clap/clap.h>
#include <math.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define ID "com.example.gain"
#define NAME "Example Gain"

// Ids, ranges and steps of parameters are in songs. Never change or reuse them.
enum { GAIN = 1 };
static const double MIN = -60, MAX = 12, DEFAULT = 0;

typedef struct {
   clap_plugin_t plugin;
   const clap_host_t *host;
   _Atomic double gain_db; // written by both threads
   double rate, gain;      // audio thread
} Self;

static Self *self(const clap_plugin_t *p) { return p->plugin_data; }
static double clamp(double v) { return isfinite(v) ? fmin(fmax(v, MIN), MAX) : DEFAULT; }

// ---- sound: no allocation, lock, file, log or wait in here ----------------------

static void take(Self *s, const clap_event_header_t *e) {
   if (e->space_id != CLAP_CORE_EVENT_SPACE_ID) return;
   if (e->type == CLAP_EVENT_PARAM_VALUE) {
      const clap_event_param_value_t *v = (const clap_event_param_value_t *)e;
      if (v->param_id == GAIN) atomic_store(&s->gain_db, clamp(v->value));
   }
}

static clap_process_status process(const clap_plugin_t *p, const clap_process_t *b) {
   Self *s = self(p);
   const clap_input_events_t *events = b->in_events;
   const uint32_t count = events->size(events);
   const double glide = 1 - exp(-1 / (0.005 * s->rate)); // 5 ms, against clicks
   uint32_t next = 0;
   for (uint32_t from = 0; from < b->frames_count;) {
      // Events first, then the sound up to the next one.
      uint32_t to = b->frames_count;
      for (; next < count; next++) {
         const clap_event_header_t *e = events->get(events, next);
         if (e->time > from) {
            if (e->time < to) to = e->time;
            break;
         }
         take(s, e);
      }
      const double target = pow(10, atomic_load(&s->gain_db) / 20);
      for (uint32_t i = from; i < to; i++) {
         s->gain += glide * (target - s->gain);
         for (uint32_t c = 0; c < b->audio_outputs[0].channel_count; c++)
            b->audio_outputs[0].data32[c][i] = b->audio_inputs[0].data32[c][i] * (float)s->gain;
      }
      from = to;
   }
   for (; next < count; next++) take(s, events->get(events, next));
   return CLAP_PROCESS_CONTINUE;
}

static void reset(const clap_plugin_t *p) { self(p)->gain = pow(10, atomic_load(&self(p)->gain_db) / 20); }

// ---- parameters -----------------------------------------------------------------

static uint32_t param_count(const clap_plugin_t *p) { return 1; }
static bool param_info(const clap_plugin_t *p, uint32_t index, clap_param_info_t *info) {
   if (index != 0) return false;
   memset(info, 0, sizeof *info);
   info->id = GAIN;
   info->flags = CLAP_PARAM_IS_AUTOMATABLE;
   info->min_value = MIN, info->max_value = MAX, info->default_value = DEFAULT;
   snprintf(info->name, sizeof info->name, "Gain");
   return true;
}
static bool param_value(const clap_plugin_t *p, clap_id id, double *value) {
   if (id != GAIN) return false;
   *value = atomic_load(&self(p)->gain_db);
   return true;
}
static bool param_text(const clap_plugin_t *p, clap_id id, double value, char *out, uint32_t size) {
   return id == GAIN && snprintf(out, size, "%.1f dB", value) > 0;
}
static bool param_parse(const clap_plugin_t *p, clap_id id, const char *text, double *value) {
   char *end;
   const double v = strtod(text, &end);
   if (id != GAIN || end == text) return false;
   *value = clamp(v);
   return true;
}
// The host calls it while nothing plays.
static void param_flush(const clap_plugin_t *p, const clap_input_events_t *in, const clap_output_events_t *out) {
   for (uint32_t i = 0; i < in->size(in); i++) take(self(p), in->get(in, i));
}
static const clap_plugin_params_t params = {param_count, param_info, param_value, param_text, param_parse, param_flush};

// ---- settings: the number of the layout comes first, so that it can grow ---------

static bool save(const clap_plugin_t *p, const clap_ostream_t *stream) {
   const struct { uint32_t layout, unused; double gain_db; } data = {1, 0, atomic_load(&self(p)->gain_db)};
   const char *at = (const char *)&data;
   for (size_t left = sizeof data; left;) { // a stream may take less than all
      const int64_t done = stream->write(stream, at, left);
      if (done <= 0) return false;
      at += done, left -= done;
   }
   return true;
}
static bool load(const clap_plugin_t *p, const clap_istream_t *stream) {
   struct { uint32_t layout, unused; double gain_db; } data;
   char *at = (char *)&data;
   for (size_t left = sizeof data; left;) {
      const int64_t done = stream->read(stream, at, left);
      if (done <= 0) return false;
      at += done, left -= done;
   }
   if (data.layout != 1) return false;
   atomic_store(&self(p)->gain_db, clamp(data.gain_db));
   // Hosts show the old values until they are told.
   const clap_host_t *host = self(p)->host;
   const clap_host_params_t *shown = host->get_extension(host, CLAP_EXT_PARAMS);
   if (shown) shown->rescan(host, CLAP_PARAM_RESCAN_VALUES);
   return true;
}
static const clap_plugin_state_t state = {save, load};

// ---- ports ----------------------------------------------------------------------

static uint32_t port_count(const clap_plugin_t *p, bool is_input) { return 1; }
static bool port_info(const clap_plugin_t *p, uint32_t index, bool is_input, clap_audio_port_info_t *info) {
   if (index != 0) return false;
   memset(info, 0, sizeof *info);
   info->id = is_input ? 0 : 1;
   info->flags = CLAP_AUDIO_PORT_IS_MAIN;
   info->channel_count = 2;
   info->port_type = CLAP_PORT_STEREO;
   info->in_place_pair = CLAP_INVALID_ID;
   snprintf(info->name, sizeof info->name, "Main");
   return true;
}
static const clap_plugin_audio_ports_t ports = {port_count, port_info};

// ---- life -----------------------------------------------------------------------

static bool init(const clap_plugin_t *p) { return true; }
static void destroy(const clap_plugin_t *p) { free(self(p)); }
static bool activate(const clap_plugin_t *p, double rate, uint32_t min, uint32_t max) {
   self(p)->rate = rate; // allocate buffers here, for `max` frames
   reset(p);
   return true;
}
static void deactivate(const clap_plugin_t *p) {}
static bool start(const clap_plugin_t *p) { return true; }
static void stop(const clap_plugin_t *p) {}
static void on_main_thread(const clap_plugin_t *p) {}
static const void *extension(const clap_plugin_t *p, const char *id) {
   if (!strcmp(id, CLAP_EXT_AUDIO_PORTS)) return &ports;
   if (!strcmp(id, CLAP_EXT_PARAMS)) return &params;
   if (!strcmp(id, CLAP_EXT_STATE)) return &state;
   return NULL;
}

static const char *const features[] = {CLAP_PLUGIN_FEATURE_AUDIO_EFFECT, CLAP_PLUGIN_FEATURE_UTILITY, CLAP_PLUGIN_FEATURE_STEREO, NULL};
static const clap_plugin_descriptor_t descriptor = {
   .clap_version = CLAP_VERSION_INIT,
   .id = ID, .name = NAME, .vendor = "Example", .version = "1.0.0",
   .url = "https://github.com/OWNER/REPOSITORY",
   .manual_url = "", .support_url = "", .description = "Makes it louder or softer.",
   .features = features,
};

static uint32_t plugin_count(const clap_plugin_factory_t *f) { return 1; }
static const clap_plugin_descriptor_t *plugin_at(const clap_plugin_factory_t *f, uint32_t index) { return index ? NULL : &descriptor; }
static const clap_plugin_t *create(const clap_plugin_factory_t *f, const clap_host_t *host, const char *id) {
   if (!clap_version_is_compatible(host->clap_version) || strcmp(id, ID)) return NULL;
   Self *s = calloc(1, sizeof *s);
   if (!s) return NULL;
   s->host = host;
   atomic_init(&s->gain_db, DEFAULT);
   s->plugin = (clap_plugin_t){&descriptor, s, init, destroy, activate, deactivate, start, stop, reset, process, extension, on_main_thread};
   return &s->plugin;
}
static const clap_plugin_factory_t factory = {plugin_count, plugin_at, create};

static bool entry_init(const char *path) { return true; }
static void entry_deinit(void) {}
static const void *entry_factory(const char *id) { return strcmp(id, CLAP_PLUGIN_FACTORY_ID) ? NULL : &factory; }
CLAP_EXPORT const clap_plugin_entry_t clap_entry = {CLAP_VERSION_INIT, entry_init, entry_deinit, entry_factory};
