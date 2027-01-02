"""Two copies with empty plug-in lists, playing the same three instruments. Ben's Moss is in Chinese."""
import math
import struct
import wave


def riff():
    body = b"\0\xff\x03\x04Line"
    for key in (60, 36, 38, 42, 69, 64, 67, 60):
        body += bytes([0, 144, key, 105, 24, 128, key, 0])
    body += b"\0\xff\x2f\0"
    return struct.pack(">4sIHHH4sI", b"MThd", 6, 0, 1, 48, b"MTrk", len(body)) + body


def select(name):
    anna.do('click "Instrument"', "type " + name, "key enter")
    expect(f'slot "{name}" of "everybody"')
    anna.do("wait-idle", "shot " + name + ".png")


together("size 1440,928", "size 1440,928")
(anna.folder / "riff.mid").write_bytes(riff())
anna.do("key enter", "choose riff.mid", "key cmd-i")
expect('"Line" Instrument')
anna.do("wait-idle", "shot start.png")
anna.do("click 300,872", "key enter")
select("Synth")
ben.do("click 300,872", "click #instrument-slot", "drag #knob-2001 #knob-2001+0,-16", "click #effect-close")
agree()
anna.do("click #instrument-presets", "click #preset-3", "click #effect-close",
        "click #instrument-slot+41,0", "type Drums", "key enter")
expect('slot "Drums" of "everybody"')
anna.do("click #pad-38", "wait-for #strike-decay", "drag #strike-decay #strike-decay+60,0", "click #part-1",
        "wait-idle", "shot Drums.png")
expect('knob "Snare" "Decay"')
anna.do("click #knob-2220", "wait-for #card-item-7", "click #card-item-7", "wait-idle", "shot Drums-sounds.png",
        "key enter")
expect('knob "Snare" "Sound" Wire Snare')
ben.do("click 300,872", "click #instrument-slot", "wait-for #pad-38", "click #pad-38", "wait-idle",
       "shot Drums.png", "click #effect-close")
anna.do("click #effect-close")
anna.do("click #instrument-slot+41,0", "type Sampler", "key enter")
expect('slot "Sampler" of "everybody"')
anna.do("click #effect-close")
with wave.open(str(anna.folder / "pluck.wav"), "wb") as f:
    f.setparams((1, 2, 48000, 0, "NONE", ""))
    f.writeframes(b"".join(struct.pack("<h", round(12500 * math.exp(-i/11500) *
                    math.sin(i * math.tau * 262 / 48000))) for i in range(48000)))
anna.do("click 299,274", "key enter", "choose pluck.wav", "key cmd-shift-i")
anna.until('region "pluck"')
anna.do("wait-idle", "shot imported.png")
anna.do("drag 515,288 320,860")
anna.until("here sample Ready")
anna.do("shot after.png")
ben.until("here sample Ready")
anna.do("click 300,870", "click #instrument-slot")
anna.do("click #tab-60101-1", "wait-for #grip-60108",
        "drag #grip-60108 #grip-60108+-145,0", "wait-idle",
        "double #knob-60102", "key cmd-a", "type 100 ms", "key enter", "wait-idle")
expect("fade 4800")
ben.do("click 300,872", "click #instrument-slot", "wait-for #grip-60108")
for page, name in enumerate(("Sample", "Mapping", "Modulation")):
    command = f"click #Page-{page}"
    together(command, command)
    picture = f"shot Sampler-{name}.png"
    together("wait-idle", "wait-idle")
    together(picture, picture)
together("click #Page-0", "click #Page-0")
anna.do("click #tab-2040-1")
expect('knob "" "Mode" One Shot')
# Release a One Shot while it is playing, then switch to Classic with a loop.
anna.do("click #play-sample", "click #tab-2040-0", "click #effect-close")
agree()
# Remove the old audio region. Only Sampler should be heard in the bounce.
anna.do("click 515,288", "key backspace")
agree()
ben.do("click #part-0", "wait-for #tab-2000-0", "click #tab-2000-0",
       "drag #knob-2001 #knob-2001+0,18", "click #effect-close")
before = expect('knob "" "Filter" Low Pass')
assert 'knob "" "Cutoff"' in before and 'region "pluck"' not in before
ben.do("double 504,873", "wait-idle", "click #roll-pencil", "click 620,763", "shot notes.png")
after = agree()
assert after.count("    note ") > before.count("    note "), after
for command in ("key cmd-b", "choose shared.wav", "click #bounce-ok"):
    together(command, command)
anna.until("Bounced to “shared.wav”")
ben.until("已并轨到“shared.wav”")
_, _, peak, db = compare("shared.wav")
assert 0.01 < peak < 1 and db == -math.inf
