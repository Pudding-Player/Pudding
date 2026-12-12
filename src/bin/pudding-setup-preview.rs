// 原生预览仅渲染组件，无需组装或嵌入安装载荷。
const MANIFEST: &[u8] = &[];
const PAYLOAD: &[u8] = &[];
#[path = "../setup_app.rs"]
#[allow(dead_code)]
mod setup_app;
fn main() {
    #[cfg(debug_assertions)]
    setup_app::preview().expect("native installer preview");
    #[cfg(not(debug_assertions))]
    panic!("安装器预览仅用于开发构建");
}
