use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use tokio::sync::oneshot;
use windows::{
    Win32::{
        Foundation::{E_ABORT, E_FAIL},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_RECYCLEONDELETE,
            FileOperation, IFileOperation, IFileOperationProgressSink,
            IFileOperationProgressSink_Impl, IShellItem,
        },
    },
    core::{Error, HRESULT, PCWSTR, Ref, Result, implement},
};

use super::{item, item_path, with_com};
mod receipt;
use receipt::Receipt;

/// Recycle one previously confirmed file or directory on a private COM apartment.
/// The same identity predicate runs before parsing the shell item and again
/// for the concrete item that the Shell is about to process.
pub async fn recycle_workspace_folder(
    path: PathBuf,
    validate: impl Fn(&Path) -> bool + Send + 'static,
) -> std::result::Result<(), String> {
    let (answer, result) = oneshot::channel();
    std::thread::Builder::new()
        .name("nsh-recycle-workspace".into())
        .spawn(move || {
            let returned = with_com(|| recycle(path, validate))
                .and_then(|answer| answer)
                .map_err(|error| error.message());
            let _ = answer.send(returned);
        })
        .map_err(|error| error.to_string())?;
    result
        .await
        .map_err(|_| "系统回收站未返回结果。".to_owned())?
}

fn rejected() -> Error {
    Error::new(E_ABORT, "确认的项目已变更。")
}

type Validate = Box<dyn Fn(&Path) -> bool>;

fn recycle(path: PathBuf, validate: impl Fn(&Path) -> bool + 'static) -> Result<()> {
    let receipt = Rc::new(Receipt::default());
    let progress: IFileOperationProgressSink = if validate(&path) {
        RecycleProgress {
            validate: Box::new(validate),
            receipt: receipt.clone(),
        }
        .into()
    } else {
        return Err(rejected());
    };
    let original = item(&path)?;
    // SAFETY: each interface is created, used and dropped on this COM apartment.
    let aborted = unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_RECYCLEONDELETE,
        )?;
        operation.DeleteItem(&original, &progress)?;
        operation.PerformOperations()?;
        operation.GetAnyOperationsAborted()?.as_bool()
    };
    if receipt.confirmed(aborted) {
        Ok(())
    } else {
        Err(Error::new(E_FAIL, "系统未确认此项目已移入回收站。"))
    }
}

#[implement(IFileOperationProgressSink)]
struct RecycleProgress {
    validate: Validate,
    receipt: Rc<Receipt>,
}

impl IFileOperationProgressSink_Impl for RecycleProgress_Impl {
    fn PreDeleteItem(&self, flags: u32, source: Ref<IShellItem>) -> Result<()> {
        // Do not let a permanent-delete fallback proceed. The subsequent
        // callback must also return the actual recycled shell item.
        if flags & windows::Win32::UI::Shell::TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return Err(E_ABORT.into());
        }
        let path = item_path(source.ok()?)?.ok_or_else(rejected)?;
        if self.receipt.accepts_source((self.validate)(&path)) {
            Ok(())
        } else {
            Err(rejected())
        }
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        recycled: Ref<IShellItem>,
    ) -> Result<()> {
        // PostDeleteItem reports the actual action, including an IShellItem
        // representing its result in the Recycle Bin. A successful queue or
        // a missing path provides no such receipt.
        self.receipt.record(result.is_ok(), recycled.ok().is_ok());
        Ok(())
    }

    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, result: HRESULT) -> Result<()> {
        result.ok()
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Err(E_ABORT.into())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Err(E_ABORT.into())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Err(E_ABORT.into())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Err(E_ABORT.into())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}
