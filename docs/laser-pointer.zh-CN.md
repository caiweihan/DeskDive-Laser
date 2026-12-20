# 重大功能提案 · 用鼠标为全双工对话指明位置

[English](laser-pointer.md) · [返回项目首页](../README.zh-CN.md)

## 解决什么问题？

我用 DeskDive 读论文时，想让它解释的符号，往往恰好是我叫不出名字的那个。我希望能**指着它问「这是什么意思？」**。但现在一移动鼠标，任务就可能暂停。

DeskDive 已经允许我在它说话时随时插话。如果双方还能同时在屏幕上交流，全双工的体验就更完整了。**我可以边说边指，DeskDive 可以边讲边操作。** 它在讲解图表时，我能指着某个尖峰问「为什么这里突然升高了？」。它在处理列表时，我也能从五个一模一样的按钮中指给它看我要哪一个，省去从上往下数行的麻烦。

据我们所知，如果合入这项功能，DeskDive 将成为首个允许用户用鼠标指示屏幕内容、同时由智能体继续控制系统光标的全双工 Computer Use Agent。只用几秒钟的演示，用户就能看出 DeskDive 在开源桌面智能体中独特的交互体验。

| [▶ 指着论文公式提问 · 49 秒](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [▶ 指向目标，说「点击这个」· 40 秒](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |
|:---:|:---:|
| [![红色激光笔圈出公式（3）](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-paper.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-195910.mp4) | [![红色激光笔圈出目标 C](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/laser-target.gif)](https://raw.githubusercontent.com/caiweihan/DeskDive-Laser/laser/assets/demo-182321.mp4) |

**两段演示均在 Windows 上使用 Gemini Live 录制。** 论文演示使用适配 v0.4.1 的新版。约第 26 秒，页面保持静止，用户用红色激光笔圈出公式（3）。点击演示保留了 v0.4.0 原型的实测录像。点击动图可查看带声音的 4K 原视频。激光笔目前仅支持 Windows，Linux 和 macOS 尚未测试。

## 建议的交互与架构设计

根据 [#160 中维护者的反馈](https://github.com/lymvista/DeskDive/issues/160#issuecomment-7868988190)，这一版把指示状态限定在当前桌面会话。只有指示和拖尾淡出时才需要定时刷新。

**为什么要按住 F8？** 用户用一个明确的手势表达「看这里」，松手即结束。功能默认关闭。启用后会占用 F8，只有**持续按住实体 F8**，鼠标移动才会控制红点。程序注入的 F8 无法启动指示，也不需要用户记得再按一次来关闭。

- 松开 F8 立即恢复原有接管规则。下一次移动鼠标超过原有阈值就会暂停自动化。仅松开按键不会暂停。
- 点击、滚动或按下其他实体按键都会结束指示。**点击和滚动作用于系统光标所在位置**，它可能离红点很远。
- 红点只表达位置，不能自行点击，也不能批准本地 `Confirm` 确认。连按两次 Esc 和悬浮栏 Stop 仍可停止任务。

本地确认及复查、Calm 点击前检查都会暂停指示。切换前台窗口或检测到 F8 已松开时，鼠标恢复普通操作。前台窗口已提权或权限状态无法判断时，无法启动激光笔。详见[安全说明](../SECURITY.md)。

## 模型看到了什么？

桌面采集期间，DeskDive 会暂时隐藏激光笔，外部录屏仍可在平时看到它。变化检测、验证和本地确认使用原图。实时对话只在发送给模型的图像副本上绘制红点。屏幕内容静止时，单独移动红点也能触发下一次限频更新。松开后最后的标记最多保留三秒，模型仍可能认错目标。
