//! 构建脚本：在 Windows 上把版本信息与发布者元数据嵌入 `review-workbench.exe`。

#![allow(clippy::print_stdout)]

fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=review-workbench.rc");
        // 资源编译失败不阻断构建（例如缺少 Windows SDK），但会在可执行文件属性中体现。
        if let Err(error) =
            embed_resource::compile("review-workbench.rc", embed_resource::NONE).manifest_optional()
        {
            println!("cargo:warning=embed Windows resources failed: {error:?}");
        }
    }
}
