use super::*;

pub(super) fn pick(
    host: &ElementRef,
    dialog: SaveDialog,
) -> impl Future<Output = Result<Option<PathBuf>, String>> + use<> {
    #[cfg(not(test))]
    {
        nsh_platform_windows::pick_workbench_save_path(host, dialog)
    }
    #[cfg(test)]
    {
        let _ = host;
        pick_save_path(dialog)
    }
}

pub(super) fn ask(
    host: &ElementRef,
    path: String,
) -> impl Future<Output = Result<bool, String>> + use<> {
    const DESCRIPTION: &str = "保存将替换此文件的内容。";
    let options = nsh_base::alert_dialog()
        .title("覆盖已有文件？")
        .description(DESCRIPTION)
        .cancel("continue", "取消覆盖")
        .destructive("overwrite", "覆盖文件")
        .close_on_escape(true)
        .close_on_backdrop_press(true);
    #[cfg(not(test))]
    {
        nsh_platform_windows::show_file_overwrite_confirmation(host, options, path)
    }
    #[cfg(test)]
    {
        let _ = host;
        let answer = options.description(format!("{path}\n{DESCRIPTION}")).show();
        async move { Ok(answer.await?.action.as_deref() == Some("overwrite")) }
    }
}
