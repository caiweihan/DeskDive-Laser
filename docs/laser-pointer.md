# Major feature proposal · Pointing in a full-duplex conversation

[简体中文](laser-pointer.zh-CN.md) · [Back to DeskDive Laser](../README.md)

## What problem does this solve?

When I ask DeskDive about a paper, the symbol I want it to explain is often the very thing I don’t know how to name. I’d love to **point at it and ask “What does this mean?”** Moving my mouse to show it can pause the task.

One of my favorite things about DeskDive is that I can jump in while it’s speaking. I think we can make that full-duplex experience feel more complete on screen, too. **I can talk and point while DeskDive talks and acts.** As it explains a chart, I can point to a spike and ask “Why here?” If it’s working through a list, I can show it which of five identical buttons I mean without counting rows out loud.

To our knowledge, this would make DeskDive the first full-duplex computer-use agent that lets you point with your mouse while the agent keeps control of the system cursor. That could set DeskDive apart from other open-source agents. You can see the difference in a single gesture.

| [▶ Ask about an equation · 32s](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [▶ Point and say “click this” · 40s](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |
|:---:|:---:|
| [![Red laser circling equation (4)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-paper.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [![Red laser circling target C](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-target.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |

**Both demos were recorded and verified on Windows with Gemini Live. Linux and macOS have not been tested.** The prototype implements laser input and rendering on Windows only. Click either preview to download the full 4K MP4 with audio.

## Proposed behavior & architectural fit

I built a [prototype in my fork](https://github.com/caiweihan/DeskDive-Laser/tree/laser) and would like to discuss this as a **major feature** before opening a PR.

**Why hold F8?** It gives “look here” a deliberate gesture that ends as soon as I let go. The feature is off by default. Once enabled, it reserves F8. Mouse motion controls the red dot **only while the user physically holds F8**. Injected F8 cannot start it, and there’s no toggle to forget.

- Release F8 and normal takeover resumes immediately. The next movement past the usual threshold pauses automation. Release alone does not pause it.
- A click, scroll or another physical key ends pointing. **Clicks and scrolling act at the system cursor**, which may be far from the dot.
- The dot conveys a location. It cannot click or approve a local `Confirm`. Double Escape and HUD Stop remain available.

This is a narrow exception to [physical takeover](https://github.com/lymvista/DeskDive/blob/7d1fec8/SECURITY.md#security-model-and-boundaries). **Would you accept this gesture under the [safety rules](https://github.com/lymvista/DeskDive/blob/7d1fec8/CONTRIBUTING.md#safety-and-protocols)?** I’d give local confirmation and the Calm pre-click guard priority by suspending pointing during both. That part still needs implementation and testing.

## Current workaround or tested alternatives (optional)

Today I can describe the location or take over and resume. The Windows prototype reuses the Win32 hooks, native HUD renderer and live frames without new dependencies or tools. Recordings can show the dot while the HUD keeps its capture exclusions. Live frames can retain the last mark for up to three seconds, so the model can still misidentify a target.
