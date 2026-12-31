# Virtual audio interface

[中文](../../zh/development/virtual-interface.md)

Use this when you change how Moss opens, tests or records an input. `scripts/virtual-interface/` holds a small Core Audio driver that gives a virtual Mac an audio interface with any arrangement of channels. Each input channel plays a tone of its own, so a check can tell which channel arrived where. Nobody has to own the hardware.

**Only a virtual Mac for tests gets this driver.** `install.sh` refuses on any other computer, and so does a driven Moss. It has an ad hoc signature. We have seen macOS 15.7 load it in a virtual Mac with System Integrity Protection off. Nobody has tried it with the protection on. Do not turn the protection off for it.

## Shapes

An interface can spread its channels over several Core Audio streams, and the number of channels can fall at high sample rates. `shapes.h` lists the arrangements:

| Shape | Streams at 44.1 and 48 kHz | At 88.2 and 96 kHz | At 176.4 and 192 kHz |
| --- | --- | --- | --- |
| `stereo` | 2 | 2 | 2 |
| `six-pairs` | 2 2 2 2 2 2 | the same | the same |
| `eight-and-ten` | 8 10 | the same | the same |
| `four-mono` | 1 1 1 1 | the same | the same |
| `fewer-pairs` | 2 2 2 2 2 2 | 2 2 2 2 | 2 2 2 |
| `fewer-channels` | 12 | 8 | 6 |

`stereo` stores 32-bit floating point, the others 24-bit whole numbers. Each has a stereo output that throws its sound away. Input channel 1 plays 400 Hz, and each next one 50 Hz more, with a peak of 0.25. The tones depend only on the time of the device, so a gap shows as a jump in the wave.

To add a shape, add a row to `shapes.h`. The driver, the command and the check all read it.

## Install, use, remove

Build on a Mac, then run the rest in the virtual Mac. It needs `sudo` without a password there.

```sh
scripts/virtual-interface/build.sh target/virtual-interface
scripts/virtual-interface/install.sh target/virtual-interface
target/virtual-interface/interface add six-pairs
target/virtual-interface/interface rate six-pairs 96000
target/virtual-interface/interface list
target/virtual-interface/interface remove all
scripts/virtual-interface/install.sh --remove
```

`build.sh` wants a new folder each time. `add` plugs an interface in and `remove` pulls it out, also while a program records from it. `check` compares what Core Audio reports at every sample rate with the table. After a restart of the audio server no interface is there. macOS remembers the sample rate of an interface and sets it again after `add`.

macOS asks for permission before a program may hear an input, and until somebody answers, opening the input waits. A program inherits the permission of the one that started it. In our virtual Mac, the agent that starts commands has it already. Never answer that question in a script.

## The check

```sh
cargo build --release --example hear_inputs -p moss-audio-engine
python3 -I scripts/virtual-interface/check.py --tools target/virtual-interface \
    --hear target/release/examples/hear_inputs --table inputs.md
```

`check.py` plugs in every shape and opens it as Moss does, at 44.1, 48, 96 and 192 kHz and with 32, 64, 256 and 1024 frames. It passes only if every channel is shown, opened and carries its own tone. It ends with status 3 if the driver is not loaded.

A busy computer can leave out a buffer, and then the tone has a gap. macOS writes that into its log. The check reads it, tries such a run up to three times and shows how many buffers were left out. A gap that macOS does not explain fails the check.

## The whole app

```sh
cargo build --release -p moss --features drive
python3 -I scripts/virtual-interface/app.py --tools target/virtual-interface \
    --moss target/release/moss --out target/virtual-interface-app
```

`app.py` starts a visible, muted Moss with a profile of its own and works it like a person: it chooses the interface in the settings, tests the input, records from the last channel, pulls the interface out during a test and during a recording, and changes the sample rate and the buffer size. It listens to the bounce of each recording. Look at the pictures in the output folder, too. `--only record-last` runs a part of it.

`--only buffer-size-while-open` is not part of the whole run, because Moss can still stop answering there.

A driven Moss otherwise never opens a real input. `app.py` sets `MOSS_DRIVE_REAL_INPUT=1`, see [UI tests](ui-tests.md#run-one-story).

## Limits

- The interface shows how Moss handles channels, streams, rates and unplugging. It says nothing about the driver of a real interface, its clock or its latency.
- Times measured in a virtual Mac say little. Compare two versions there, not a version with a limit.
