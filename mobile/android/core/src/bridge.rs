use super::Document;
use jni::{
    JNIEnv,
    objects::{JByteArray, JClass, JString},
    sys::{jbyteArray, jstring},
};
use std::sync::Mutex;

// The single-document Activity serializes calls; an unsuccessful open never
// swaps out the current document.
static DOCUMENT: Mutex<Option<Document>> = Mutex::new(None);
fn with_doc<T>(op: impl FnOnce(&mut Document) -> Result<T, String>) -> Result<T, String> {
    let mut state = DOCUMENT.lock().map_err(|_| "文档状态不可用")?;
    op(state.as_mut().ok_or("尚未打开文档")?)
}
fn respond<T: Default>(env: &mut JNIEnv<'_>, result: Result<T, String>) -> T {
    result.unwrap_or_else(|message| {
        let _ = env.throw_new("java/io/IOException", message);
        T::default()
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_texzi_mobile_Core_open(
    mut env: JNIEnv,
    _: JClass,
    bytes: JByteArray,
) -> jstring {
    let result = (|| {
        let data = env.convert_byte_array(bytes).map_err(|e| e.to_string())?;
        let doc = Document::open(data)?;
        let text = env.new_string(doc.text()?).map_err(|e| e.to_string())?;
        *DOCUMENT.lock().map_err(|_| "文档状态不可用")? = Some(doc);
        Ok(text.into_raw())
    })();
    respond(&mut env, result)
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_texzi_mobile_Core_encode(
    mut env: JNIEnv,
    _: JClass,
    text: JString,
) -> jbyteArray {
    let result = (|| {
        let text: String = env.get_string(&text).map_err(|e| e.to_string())?.into();
        let bytes = with_doc(|doc| {
            doc.change(&text)?;
            doc.encoded()
        })?;
        Ok(env
            .byte_array_from_slice(&bytes)
            .map_err(|e| e.to_string())?
            .into_raw())
    })();
    respond(&mut env, result)
}
