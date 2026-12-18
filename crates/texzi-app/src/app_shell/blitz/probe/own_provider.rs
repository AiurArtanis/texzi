//! Metadata only, for the unshown control owned by this test thread.
//! A missing pattern is a measurement, never a reason to invent a permission.
use super::*;
use windows::Win32::Foundation::HWND;

fn inspect(hwnd: HWND) -> windows::core::Result<()> {
    // SAFETY: only this fixture's HWND. No global focus or text queries.
    unsafe {
        let client: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let cache = client.CreateCacheRequest()?;
        cache.SetTreeScope(TreeScope_Element)?;
        for id in PROPERTIES {
            cache.AddProperty(*id)?;
        }
        let field = client.ElementFromHandleBuildCache(hwnd, &cache)?;
        assert_eq!(field.CachedProcessId()? as u32, std::process::id());
        assert_eq!(field.CachedNativeWindowHandle()?, hwnd);
        let flag = |id| {
            field
                .GetCachedPropertyValueEx(id, true)
                .ok()
                .as_ref()
                .and_then(boolean)
        };
        let password = flag(UIA_IsPasswordPropertyId);
        let value = flag(UIA_IsValuePatternAvailablePropertyId);
        let text = flag(UIA_IsTextPatternAvailablePropertyId);
        let text_edit = flag(UIA_IsTextEditPatternAvailablePropertyId);
        eprintln!(
            "own Edit password={password:?} enabled={:?} Value={value:?} Text={text:?} TextEdit={text_edit:?} Text2={:?}",
            flag(UIA_IsEnabledPropertyId),
            flag(UIA_IsTextPattern2AvailablePropertyId)
        );
        if password != Some(false) {
            return Ok(());
        }
        if let Ok(v) = field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            eprintln!(
                "Value.readOnly={:?}",
                v.CurrentIsReadOnly()
                    .map(|v| v.as_bool())
                    .map_err(|e| e.code())
            );
        }
        let mut ptr = std::ptr::null_mut();
        let hr =
            (field.vtable().GetCurrentPattern)(field.as_raw(), UIA_TextEditPatternId, &mut ptr);
        eprintln!("TextEdit query hr={hr:?} null={}", ptr.is_null());
        if !ptr.is_null() {
            drop(windows::core::IUnknown::from_raw(ptr));
        }
        if text_edit.is_none() && hr.0 == 0 {
            assert_eq!(text_edit_available(&field, text_edit), Some(!ptr.is_null()));
        }
        let p: IUIAutomationTextPattern = field.GetCurrentPatternAs(UIA_TextPatternId)?;
        let selection = p.GetSelection()?;
        let count = selection.Length()?;
        eprintln!("own Edit single={}", count == 1);
        if count == 1 {
            let r = selection.GetElement(0)?;
            let collapsed = r.CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                &r,
                TextPatternRangeEndpoint_End,
            )? == 0;
            let readonly = r
                .GetAttributeValue(UIA_IsReadOnlyAttributeId)
                .ok()
                .as_ref()
                .and_then(boolean);
            eprintln!("collapsed={collapsed} range.readOnly={readonly:?}");
        }
        Ok(())
    }
}

#[test]
fn own_multiline_provider_metadata() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // SAFETY: only message-only windows on this test thread, never activated.
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE,
            windows::core::w!("EDIT").as_ptr(),
            std::ptr::null(),
            WS_CHILD | ES_MULTILINE as u32,
            0,
            0,
            320,
            100,
            HWND_MESSAGE,
            15 as _,
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        assert!(!hwnd.is_null());
        let raw = hwnd as usize;
        let worker = std::thread::spawn(move || {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let result = inspect(HWND(raw as _)).map_err(|e| e.code());
            CoUninitialize();
            result
        });
        let start = Instant::now();
        while !worker.is_finished() && start.elapsed() < Duration::from_secs(4) {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        DestroyWindow(hwnd);
        assert!(worker.is_finished(), "own control observation timed out");
        eprintln!(
            "own hidden Edit provider result={:?}",
            worker.join().unwrap()
        );
    }
}
