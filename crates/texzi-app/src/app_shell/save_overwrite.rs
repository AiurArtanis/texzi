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
    let description = crate::i18n::text("dialog.replaceDescription");
    let options = nsh_base::alert_dialog()
        .title(crate::i18n::text("saveoverwrite.replaceExistingFile"))
        .description(description)
        .cancel("continue", crate::i18n::text("saveoverwrite.cancel"))
        .destructive("overwrite", crate::i18n::text("saveoverwrite.replaceFile"))
        .close_on_escape(true)
        .close_on_backdrop_press(true);
    #[cfg(not(test))]
    {
        nsh_platform_windows::show_file_overwrite_confirmation(host, options, path)
    }
    #[cfg(test)]
    {
        let _ = host;
        let answer = options.description(format!("{path}\n{description}")).show();
        async move { Ok(answer.await?.action.as_deref() == Some("overwrite")) }
    }
}

pub(super) fn failure(
    host: &ElementRef,
    message: String,
    conflict: bool,
) -> impl Future<Output = Result<Option<String>, String>> + use<> {
    let options = nsh_base::alert_dialog()
        .title(crate::i18n::text("saveoverwrite.saveFailed"))
        .description(crate::i18n::format(
            "dialog.incomplete",
            &[("message", &message)],
        ))
        .action("retry", crate::i18n::text("common.retry"))
        .action("save-as", crate::i18n::text("common.saveAs"));
    let options = options
        .cancel("cancel", crate::i18n::text("common.cancel"))
        .close_on_escape(true);
    let options = if conflict {
        options.action("compare", crate::i18n::text("external.compare"))
    } else {
        options
    };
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
