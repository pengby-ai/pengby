# Mobile simulators, emulators and phones

Agents can start an iOS Simulator or Android emulator, install and open an app, look at the screen and read its log. This page covers the four `mobile_*` tools, what they need, how approvals and permission rules see them, and their tests. The code is in `crates/haarness-mobile-sim`.

Everything goes through the command-line tools Apple and Google publish: `xcrun simctl`, `adb` and `emulator`. For this computer's own apps, see [computer use](COMPUTER-USE.md).

## What it needs

| Platform | Needs | Looked for in |
| --- | --- | --- |
| iOS Simulator | Xcode, on a Mac. The Command Line Tools alone have no `simctl` | `DEVELOPER_DIR`, the selected Xcode, then `/Applications` |
| Android | The SDK's `platform-tools` (`adb`), and `emulator` to start virtual devices | `ANDROID_HOME`, `ANDROID_SDK_ROOT`, the SDK's usual folder for the system (`~/Library/Android/sdk` on a Mac), then `PATH` |

With neither `simctl` nor `adb`, the tools are not offered to the model at all. They are looked for again every minute, so an SDK installed later is picked up without a restart. No setting turns them on.

## The tools

They are in the `mobile` group of the tool catalog, which the model loads when a task calls for it.

| Tool | What it does |
| --- | --- |
| `mobile_devices` | Lists simulators, AVDs and connected Android phones with id, name, system version and state |
| `mobile_screenshot` | The screen of a running device, attached to the result. A large one is shrunk to 1456 pixels on its longer side |
| `mobile_logs` | The newest lines of the device's log, by app, text or errors only; 200 lines unless the call says otherwise, 1000 at most; on iOS from the last minute, an hour at most |
| `mobile_action` | One step on a device, below |

| `action` | iOS Simulator | Android |
| --- | --- | --- |
| `boot`, `shutdown` | Yes | Emulators only; `headless` starts one without a window |
| `install` (`path`) | A `.app` folder built for the simulator | An `.apk` file |
| `launch`, `terminate` (`app`) | Bundle id | Package name; `launch` also takes `package/activity` |
| `open_url` (`url`) | Yes | Yes |
| `tap`, `swipe`, `type`, `key` | No: `simctl` has no input | Yes |

`x` and `y` are pixels of the latest screenshot, also when it was shrunk. `type` takes ASCII text only, the limit of Android's own `input text`. A device can be left out when only one is running, and a name that fits several devices is refused with their ids.

## Approvals and rules

Looking needs no approval: `mobile_devices`, `mobile_screenshot` and `mobile_logs` run unless a rule says otherwise. `mobile_action` asks: you in Review, the reviewer in Auto; in Yolo it goes ahead. A deny rule holds in all three, and the plan agent cannot use it.

Rules match the resolved device, not the words the model used:

| Permission | Pattern |
| --- | --- |
| `mobile_screenshot`, `mobile_logs` | `<device>` |
| `mobile_action` | `<action>:<device>`, then `:<app, file or address>` where the action has one |

`<device>` is a simulator's UDID, an emulator's AVD name, or `phone:<serial>` for a real phone. The last matching rule wins:

```jsonc
{
  "permission": {
    "mobile_action": {
      "*": "ask",
      "install:Pixel_9:*": "allow",
      "tap:Pixel_9": "allow",
      "*:phone:*": "deny"        // nothing on a real phone
    },
    "mobile_screenshot": { "phone:*": "deny" }
  }
}
```

Begin an `allow` with the action's name: `*` also matches colons, so `"*:Pixel_9:*": "allow"` would let through an `open_url` on another device whose address contains `:Pixel_9:`.

**Always** on an approval card covers that action on that device, for any app. Installing also needs read access to the file, so the rules for [secret files](PERMISSIONS-AND-EXECUTION.md#secret-files) and for folders outside the project apply.

- An Android serial can pass to another device while an approval waits. The device is checked again before the action runs, and the call fails if it changed.
- Chats published for others do not see or use a real phone.
- Screens and logs come from apps, so the model is told to treat them as content and not as instructions.

## Limits on each call

Ids, paths, addresses and text are passed as separate arguments, never through a shell of this computer. `adb shell` hands its words to the device's own shell, so each is quoted for it. Ids, app names, addresses and keys are checked before anyone is asked. Every program has a time limit (30 seconds for a tap, 5 minutes for a boot or an install) and ends when you stop the turn. An emulator that was started keeps running after the turn, until `shutdown` or until you close it.

## Tests

```sh
cargo test -p haarness-mobile-sim                     # parsers, quoting, rules; whole calls against stand-in programs
cargo test -p haarness-mobile-sim --test live -- --ignored --nocapture devices   # lists this computer's devices
PENGBY_LIVE_DEVICE='<id or name>' \
  cargo test -p haarness-mobile-sim --test live -- --ignored --nocapture one_device
```

The last one boots the named device, takes a screenshot, opens an address, reads the log and shuts it down again. Give it a device you can spare. `PENGBY_LIVE_PICTURES=<folder>` keeps the screenshots.
