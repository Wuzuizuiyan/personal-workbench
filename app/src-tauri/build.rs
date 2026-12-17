// 正式程序和验收程序均无外置运行时。验收包的独立启动器由打包脚本校验。
fn main() {
    tauri_build::build();
}
