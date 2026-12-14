// IsleDesk 设置台 · 入口（骨架）
//
// §7.1：isle-settings 是独立 Tauri v2 进程，与内核 isled 仅经命名管道 IPC 通信；
// 设置台不参与桌面合成，不创建 DComp 视觉树、不持有 D3D11 设备。
// §8.1：原生可执行入口；debug 阶段走控制台，release 走 Windows 子系统。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // 骨架阶段：直接委托 lib 的 run()；产品化时在此注册命令、菜单与单实例锁。
    isle_settings_lib::run()
}
