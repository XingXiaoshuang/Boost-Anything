<p align="center">
  <img src="docs/images/boost-anything.png" alt="Boost-Anything · Windows x64 内存加速球" width="100%">
</p>

<p align="center">
  <a href="https://github.com/XingXiaoshuang/Boost-Anything/releases/latest/download/Boost-Anything-Setup-x64.exe"><img src="docs/images/setup.png" width="42%" alt="下载中文安装包"></a>
  &nbsp;&nbsp;
  <a href="https://github.com/XingXiaoshuang/Boost-Anything/releases/latest/download/Boost-Anything.exe"><img src="docs/images/portable.png" width="42%" alt="下载绿色单文件版"></a>
</p>

<p align="center">
  <a href="https://github.com/XingXiaoshuang/Boost-Anything/releases/latest">版本说明与校验值</a>　·　<a href="#从源码构建">从源码构建</a>　·　<a href="https://github.com/XingXiaoshuang/Boost-Anything/issues">反馈问题</a>
</p>

浏览器开着十几个标签页，后台还在编译项目。想看看内存用了多少？瞄一眼桌面上的小球就行。需要清理时，**双击小球**，手头的应用会继续运行。

Boost-Anything 用 Rust 和 GPUI 构建，适用于 **Windows 10 / 11 x64**。想先试试，下载单文件版直接运行。想要开始菜单快捷方式，选中文安装包。

## 放在顺手的地方

<table>
  <tr>
    <th width="50%">桌面加速球</th>
    <th width="50%">状态栏加速球</th>
  </tr>
  <tr>
    <td align="center" valign="middle"><br><img src="docs/images/desktop.png" width="76" height="76" alt="桌面圆球显示内存占用 43%"><br><br></td>
    <td align="center" valign="middle"><br><img src="docs/images/dock.png" width="36" height="36" alt="任务栏内的圆形内存百分比表盘"><br><br></td>
  </tr>
  <tr>
    <td>拖到工作区任意一边，鼠标离开后自动收成窄条。移回窄条即可展开，拖离边缘可保持展开。</td>
    <td>圆球嵌入主屏任务栏，居中显示内存百分比。在 Windows 10 经典任务栏上与 Argus 并用时，圆球位于 Argus 右侧、通知区箭头左侧。</td>
  </tr>
</table>

**右键**加速球或托盘图标，切换显示模式、设置开机自启或退出。**双击**加速球或托盘图标即可清理内存。清理期间再次双击，程序会忽略重复请求。

圆环每秒更新一次，数字是当前物理内存占用率。

| 🟢 青绿 | 🟡 琥珀 | 🔴 珊瑚红 |
| :---: | :---: | :---: |
| 低于 75% | 75% 至 89% | 90% 及以上 |

## 双击之后

<img src="docs/images/how-it-works.png" alt="双击浮窗启动任务，系统按需请求管理员授权，完成后显示可用内存增量" width="100%">

浮窗以普通权限运行。默认清理会按需弹出 Windows 管理员授权窗口。确认后，独立的工作进程依次请求合并相同内存页、收缩系统文件缓存、收缩进程工作集、清理低优先级备用页，完成后退出。

> **怎样看释放量？** 浮窗显示清理前后系统可用物理内存的净增量。比如可用内存从 3.0 GiB 增至 3.5 GiB，浮窗会显示 `512M`。几秒后，它会回到实时占用率。

<details>
<summary><strong>为什么内存占用又升高了？</strong></summary>

应用继续运行时，Windows 会把再次用到的数据调回内存。首次切回应用时可能有短暂延迟。内存占用率只是观察指标，日常使用流畅时可以让系统自行管理缓存。

</details>

<details>
<summary><strong>“部分释放”和“已取消”是什么意思？</strong></summary>

“部分释放”表示系统只完成了部分清理步骤。其他应用同时分配内存时，即使清理成功，可用内存的净增量也可能为零。取消 Windows 授权后，浮窗会显示“已取消”，随后恢复监测。

</details>

<details>
<summary><strong>开机自启如何生效？</strong></summary>

自启仅对当前用户生效。可以在安装时勾选，也可以随时通过右键菜单切换。使用单文件版时，建议先把程序放到固定目录。移动后在新位置重新启用自启即可。

</details>

## 从源码构建

安装 Rust 稳定版（MSVC x64，含 rustfmt 和 Clippy）、Visual Studio C++ 生成工具、带 `fxc.exe` 的 Windows SDK，以及 Inno Setup 6。构建脚本会从注册表定位 Windows SDK，也可以用环境变量 `GPUI_FXC_PATH` 指定编译器路径。

```powershell
git clone https://github.com/XingXiaoshuang/Boost-Anything.git
cd Boost-Anything
.\build.ps1 -Iscc 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'
```

将 `-Iscc` 改成实际安装路径。脚本依次运行格式检查、Clippy、单元测试、Debug 和 Release 构建，最后把单文件版和安装包写入 `dist/`。

| 想了解 | 从这里读起 |
| --- | --- |
| 内存采样、清理步骤和结果计算 | [src/boost.rs](src/boost.rs) |
| 浮窗绘制、圆环动画和状态反馈 | [src/view.rs](src/view.rs) |
| Windows 托盘、拖动、双击和开机自启 | [src/shell.rs](src/shell.rs) |
| 任务栏留位、圆球绘制与空间恢复 | [src/taskbar.rs](src/taskbar.rs) |
| 安装与卸载 | [Boost-Anything.iss](Boost-Anything.iss) |

---

遇到显示或操作问题，欢迎附上 Windows 版本、显示缩放比例、浮窗模式和复现步骤。[提交反馈](https://github.com/XingXiaoshuang/Boost-Anything/issues/new)

界面使用 [GPUI](https://www.gpui.rs/)，安装包由 [Inno Setup](https://jrsoftware.org/isinfo.php) 构建，感谢[简体中文翻译维护者](https://github.com/jrsoftware/issrc/blob/main/Files/Languages/ChineseSimplified.isl)。
