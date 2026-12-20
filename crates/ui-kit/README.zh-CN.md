# moss-ui-kit

[English](README.md)

Moss 的窗口共用[按钮、菜单等控件](src/lib.rs)，也共用图标、颜色和绘图工具。[文本框](src/text_field/mod.rs)处理选区、输入法和撤销。启用 `drive` 后，脚本可以按名称找到控件。

时间线、工程命令和截图留在应用里。至少有两处用到同一个部件，才把它放进来。

这套控件供 Moss 自己的窗口使用。这里的 GPUI 窗口不能嵌入其他宿主的窗口。
