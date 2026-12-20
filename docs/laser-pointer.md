# Major feature proposal · Pointing in a full-duplex conversation

[简体中文](laser-pointer.zh-CN.md) · [Back to DeskDive Laser](../README.md)

## What problem does this solve?

When I ask DeskDive about a paper, the symbol I want it to explain is often the very thing I don’t know how to name. I’d love to **point at it and ask “What does this mean?”** Moving my mouse to show it can pause the task.

One of my favorite things about DeskDive is that I can jump in while it’s speaking. I think we can make that full-duplex experience feel more complete on screen, too. **I can talk and point while DeskDive talks and acts.** As it explains a chart, I can point to a spike and ask “Why here?” If it’s working through a list, I can show it which of five identical buttons I mean without counting rows out loud.

To our knowledge, this would make DeskDive the first full-duplex computer-use agent that lets you point with your mouse while the agent keeps control of the system cursor. That could set DeskDive apart from other open-source agents. You can see the difference in a single gesture.

| [▶ Ask about an equation · 49s](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [▶ Point and say “click this” · 40s](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |
|:---:|:---:|
| [![Red laser circling equation (3)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-paper.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [![Red laser circling target C](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-target.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |

**Recorded on Windows with Gemini Live.** The paper demo uses the updated v0.4.1 build. At 0:26, the reader circles equation (3) while the page stays still. The click demo uses the v0.4.0 prototype. Click either preview for the full 4K recording with audio. Native pointing is currently Windows-only. Linux and macOS have not been tested.

## Proposed behavior & architectural fit

Following the [maintainer’s feedback on #160](https://github.com/lymvista/DeskDive/issues/160#issuecomment-7868988190), this version scopes the pointer to the local desktop session. The laser requests timed redraws only during a gesture and its fade.

**Why hold F8?** It gives “look here” a deliberate gesture that ends as soon as I let go. The feature is off by default. Once enabled, it reserves F8. Mouse motion controls the red dot **only while the user physically holds F8**. Injected F8 cannot start it, and there’s no toggle to forget.

- Release F8 and normal takeover resumes immediately. The next movement past the usual threshold pauses automation. Release alone does not pause it.
- A click, scroll or another physical key ends pointing. **Clicks and scrolling act at the system cursor**, which may be far from the dot.
- The dot conveys a location. It cannot click or approve a local `Confirm`. Double Escape and HUD Stop remain available.

Pointing is suspended during local confirmation, its recheck and Calm pre-click checks. A foreground change or a lost key hold restores ordinary motion. Elevated or uninspectable foreground windows cannot start a gesture. See the [safety policy](../SECURITY.md).

## What does the model see?

DeskDive hides the recordable layer during desktop capture. Change detection, verification and local confirmation use clean frames. Only the outgoing live image carries the mark. On a static screen, moving the dot triggers an update at the next allowed frame. The last mark can remain for up to three seconds after release, so a model may still misidentify a target.
