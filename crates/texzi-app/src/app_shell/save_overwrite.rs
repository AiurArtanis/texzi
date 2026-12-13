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

pub(super) fn failure(
    host: &ElementRef,
    message: String,
) -> impl Future<Output = Result<Option<String>, String>> + use<> {
    let options = nsh_base::alert_dialog()
        .title("保存失败")
        .description(format!("{message}\n保存未完成，编辑内容仍在。"))
        .action("retry", "重试")
        .action("save-as", "另存为")
        .cancel("cancel", "取消")
        .close_on_escape(true);
    #[cfg(not(test))]
    {
        nsh_platform_windows::show_save_failure(host, options)
    }
    #[cfg(test)]
    {
        let _ = host;
        let answer = options.show();
        async move { Ok(answer.await?.action.map(|action| action.to_string())) }
    }
}
