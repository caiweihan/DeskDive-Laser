# 重大功能提案 · 用鼠标为全双工对话指明位置

[English](laser-pointer.md) · [返回项目首页](../README.zh-CN.md)

## 解决什么问题？

我用 DeskDive 读论文时，想让它解释的符号，往往恰好是我叫不出名字的那个。我希望能**指着它问「这是什么意思？」**。但现在一移动鼠标，任务就可能暂停。

DeskDive 已经允许我在它说话时随时插话。如果双方还能同时在屏幕上交流，全双工的体验就更完整了。**我可以边说边指，DeskDive 可以边讲边操作。** 它在讲解图表时，我能指着某个尖峰问「为什么这里突然升高了？」。它在处理列表时，我也能从五个一模一样的按钮中指给它看我要哪一个，省去从上往下数行的麻烦。

据我们所知，如果合入这项功能，DeskDive 将成为首个允许用户用鼠标指示屏幕内容、同时由智能体继续控制系统光标的全双工 Computer Use Agent。只用几秒钟的演示，用户就能看出 DeskDive 在开源桌面智能体中独特的交互体验。

| [▶ 指着论文公式提问 · 32 秒](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [▶ 指向目标，说「点击这个」· 40 秒](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |
|:---:|:---:|
| [![红色激光笔圈出公式（4）](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-paper.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [![红色激光笔圈出目标 C](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-target.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |

**两段演示均在 Windows 上使用 Gemini Live 录制并验证。Linux 和 macOS 尚未验证。** 当前原型仅在 Windows 上实现了激光笔输入与显示。点击动图可下载带声音的完整 4K MP4。

## 建议的交互与架构设计

我在 [Fork 中做了一个原型](https://github.com/caiweihan/DeskDive-Laser/tree/laser)，希望将它作为一项**重大功能**，在提交 PR 前与维护者讨论。

**为什么要按住 F8？** 用户用一个明确的手势表达「看这里」，松手即结束。功能默认关闭。启用后会占用 F8，只有**持续按住实体 F8**，鼠标移动才会控制红点。程序注入的 F8 无法启动指示，也不需要用户记得再按一次来关闭。

- 松开 F8 立即恢复原有接管规则。下一次移动鼠标超过原有阈值就会暂停自动化。仅松开按键不会暂停。
- 点击、滚动或按下其他实体按键都会结束指示。**点击和滚动作用于系统光标所在位置**，它可能离红点很远。
- 红点只表达位置，不能自行点击，也不能批准本地 `Confirm` 确认。连按两次 Esc 和悬浮栏 Stop 仍可停止任务。

这为[物理输入接管](https://github.com/lymvista/DeskDive/blob/7d1fec8/SECURITY.md#security-model-and-boundaries)增加了一个范围有限的例外。**按照项目的[安全规范](https://github.com/lymvista/DeskDive/blob/7d1fec8/CONTRIBUTING.md#safety-and-protocols)，维护者是否接受这种手势？** 我建议在本地确认和 Calm 模式的点击前保护期间暂停指示，优先保障用户接管。这部分还需要实现和验证。

## 当前替代方案与已有尝试

目前我可以口述位置，或者接管鼠标后再让任务继续。Windows 原型复用 Win32 输入钩子、原生悬浮层渲染和实时画面传输流程，没有增加依赖或模型工具。独立的红点图层可被录屏，原有悬浮栏保持截图排除策略。实时模型画面最多还会保留最后的标记三秒，模型仍有可能认错目标。
