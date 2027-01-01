# Virtual audio interface

[中文](../../zh/development/virtual-interface.md)

Use this when you change how Moss opens, tests or records an input. `scripts/virtual-interface/` holds a small Core Audio driver that gives a virtual Mac an audio interface. It comes in the shapes below, and you can add others. Each input channel plays a tone of its own, so a check can tell which channel arrived where. Nobody has to own the hardware.

**Only a virtual Mac for tests gets this driver.** `install.sh` refuses on any other computer, and the driver itself does not start there. It has an ad hoc signature. We have seen macOS 15.7 load it in a virtual Mac with System Integrity Protection off. Nobody has tried it with the protection on. Do not turn the protection off for it.

## Shapes

An interface can spread its channels over several Core Audio streams, and the number of channels can fall at high sample rates. `shapes.h` lists the arrangements:

| Shape | Streams at 44.1 and 48 kHz | At 88.2 and 96 kHz | At 176.4 and 192 kHz |
| --- | --- | --- | --- |
| `stereo` | 2 | 2 | 2 |
| `six-pairs` | 2 2 2 2 2 2 | the same | the same |
| `two-and-twelve` | 2 12 | the same | the same |
| `eight-and-ten` | 8 10 | the same | the same |
| `four-mono` | 1 1 1 1 | the same | the same |
| `fewer-pairs` | 2 2 2 2 2 2 | 2 2 2 2 | 2 2 2 |
| `fewer-channels` | 12 | 8 | 6 |

`stereo` stores 32-bit floating point, the others 24-bit whole numbers. Each has a stereo output that throws its sound away. Input channel 1 plays 401 Hz, and each next one 50 Hz more, with a peak of 0.25. The tones depend only on the time of the device, so a gap shows as a jump in the wave. Together they repeat only after a whole second.

To add a shape, add a row to `shapes.h`. The driver, the command and the check all read it.

## Install, use, remove

Build on a Mac with Apple silicon, then run the rest in a virtual Mac with macOS 14 or later. It needs `sudo` without a password there. Installing and removing restart the audio server, which interrupts all sound in the virtual Mac.

```sh
scripts/virtual-interface/build.sh target/virtual-interface
scripts/virtual-interface/install.sh target/virtual-interface
target/virtual-interface/interface add six-pairs
target/virtual-interface/interface rate six-pairs 96000
target/virtual-interface/interface list
target/virtual-interface/interface remove all
```

When you are done, `scripts/virtual-interface/install.sh --remove` takes the driver out again. macOS keeps the last settings of each interface in `/Library/Preferences/Audio`, and the empty folder `/Library/Audio/Plug-Ins/HAL` stays, too.

`build.sh` does not replace a driver that it has built, so give it a new folder each time. `add` plugs an interface in and `remove` pulls it out, also while a program records from it. `check` compares what Core Audio reports at every sample rate with the table. `output stereo` makes an interface the output of the system, and `output stereo six-pairs 5` changes to the second one after 5 ms. After a restart of the audio server no interface is there. While no interface is plugged in, programs see the same audio devices as without the driver. If there is no other input, macOS makes the interface the default input. We have seen macOS set the last sample rate of an interface again after `add`, so set the rate that you need.

macOS asks for permission before a program may hear an input, and until somebody answers, opening the input can wait. If the question appears, stop the check. A script never answers it.

macOS can also ask for access to the system audio when an interface is pulled out. This happens when a program, or an audio unit of macOS in it, removes its callback from a device that is gone. The call then waits until somebody answers. Moss leaves such a callback where it is, so if the question appears, stop the check and look for the call that waits.

## The check

```sh
cargo build --locked --release --example hear_inputs -p moss-audio-engine
python3 -I scripts/virtual-interface/check.py --tools target/virtual-interface \
    --hear target/release/examples/hear_inputs --table target/inputs.md
```

`check.py` plugs in every shape and opens it as Moss does, at 44.1, 48, 96 and 192 kHz with 256 frames, and at 48 kHz also with 32, 64 and 1024. It passes only if every channel is shown, opened and carries its own tone, as loud as the interface plays it, without a gap for two seconds. It ends with status 3 if the driver is not loaded.

A busy computer can leave out a buffer, and then the tone has a gap. macOS writes that into its log. The check reads it and repeats such a run, up to ten times in all, with a longer pause each time. The column “Tries” shows it. A gap that macOS does not explain fails at once.

macOS also leaves out a buffer if Moss itself takes too long with one, and its log does not tell the two apart. If many runs need several tries, run the check with an older version right after it and compare.

## The whole app

```sh
cargo build --locked --release -p moss --features drive
python3 -I scripts/virtual-interface/app.py --tools target/virtual-interface \
    --moss target/release/moss --out target/virtual-interface-app
```

`app.py` starts a visible, muted Moss with a profile of its own and works it like a person: it chooses the interface in the settings, tests the input, records from the last channel, pulls the interface out during a test and during a recording, also when it is the output as well, moves the output of the system twice within moments, and changes the sample rate and the buffer size, also while the input is open. It looks for the right tone in the bounce of each recording. It does not count single gaps there, `check.py` does that. Look at the pictures in the output folder, too. `--only record-last` runs a part of it.

In a virtual Mac, the timers of Moss sometimes stand still for seconds or minutes while it records. The playhead goes on, but the recorded region stops growing and the script gets no answer. The reason is the slow screen of the virtual Mac: each picture waits for it (`nextDrawable`), and when one is done, the next is already due. On macOS 15, pictures that are due go before timers.

After three minutes without an answer the step fails with “expected a reply”. Then look at the main thread in `sample.txt`. If it is nearly always in `nextDrawable`, Moss only waits for the screen. Run the step again when the computer has less to do. If it is somewhere else, Moss hangs there.

A driven Moss opens no other input than this interface. `app.py` sets `MOSS_DRIVE_VIRTUAL_INTERFACE=1`, see [UI tests](ui-tests.md#run-one-story).

## Limits

- The interface shows how Moss handles channels, streams, rates and unplugging. It says nothing about the driver of a real interface, its clock or its latency.
- Times measured in a virtual Mac say little. Compare two versions there, not a version with a limit.
