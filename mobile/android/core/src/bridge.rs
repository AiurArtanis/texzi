use super::Document;
use jni::{
    JNIEnv,
    objects::{JByteArray, JClass, JString},
    sys::{jbyteArray, jstring},
};
fn respond<T: Default>(env: &mut JNIEnv<'_>, result: Result<T, String>) -> T {
    result.unwrap_or_else(|message| {
        let _ = env.throw_new("java/io/IOException", message);
        T::default()
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_texzi_mobile_Core_read(
    mut env: JNIEnv,
    _: JClass,
    bytes: JByteArray,
) -> jstring {
    let result = (|| {
        let data = env.convert_byte_array(bytes).map_err(|e| e.to_string())?;
        let doc = Document::open(data)?;
        Ok(env
            .new_string(doc.text()?)
            .map_err(|e| e.to_string())?
            .into_raw())
    })();
    respond(&mut env, result)
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_texzi_mobile_Core_encodeEdit(
    mut env: JNIEnv,
    _: JClass,
    original: JByteArray,
    text: JString,
) -> jbyteArray {
    let result = (|| {
        let original = env
            .convert_byte_array(original)
            .map_err(|e| e.to_string())?;
        let text: String = env.get_string(&text).map_err(|e| e.to_string())?.into();
        let bytes = Document::encode_edit(original, &text)?;
        Ok(env
            .byte_array_from_slice(&bytes)
            .map_err(|e| e.to_string())?
            .into_raw())
    })();
    respond(&mut env, result)
}
