//! JNI surface for `com.nukuhack.image.NativeTex`. Deliberately tiny: byte[]/String in, byte[]/String[] out.
//! Every entry point is wrapped in `catch_unwind`, failures become `java.io.IOException`.
use crate::codec::{self, Target};
use crate::convert::{self, Options};
use jni::objects::{JByteArray, JClass, JObjectArray, JString};
use jni::sys::{jboolean, jint, jobjectArray, jstring};
use jni::JNIEnv;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

fn throw(env: &mut JNIEnv, msg: &str) {
    if !env.exception_check().unwrap_or(false) {
        let _ = env.throw_new("java/io/IOException", msg);
    }
}

fn guarded<T>(env: &mut JNIEnv, default: T, f: impl FnOnce(&mut JNIEnv) -> crate::Result<T>) -> T {
    match catch_unwind(AssertUnwindSafe(|| f(env))) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            throw(env, &e.to_string());
            default
        }
        Err(_) => {
            throw(env, "internal error in native texture library (panic)");
            default
        }
    }
}

fn jerr(e: jni::errors::Error) -> crate::TexError {
    crate::TexError::msg(format!("JNI: {e}"))
}

#[no_mangle]
pub extern "system" fn Java_com_nukuhack_image_NativeTex_version<'l>(
    env: JNIEnv<'l>,
    _c: JClass<'l>,
) -> jstring {
    env.new_string(env!("CARGO_PKG_VERSION"))
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Returns `[w:u32 LE][h:u32 LE][rgba...]`.
#[no_mangle]
pub extern "system" fn Java_com_nukuhack_image_NativeTex_decodeDds<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    dds: JByteArray<'l>,
) -> jni::sys::jbyteArray {
    guarded(&mut env, std::ptr::null_mut(), |env| {
        let bytes = env.convert_byte_array(&dds).map_err(jerr)?;
        let img = codec::decode_dds(&bytes)?;
        let mut out = Vec::with_capacity(8 + img.pixels.len());
        out.extend_from_slice(&img.width.to_le_bytes());
        out.extend_from_slice(&img.height.to_le_bytes());
        out.extend_from_slice(&img.pixels);
        Ok(env.byte_array_from_slice(&out).map_err(jerr)?.into_raw())
    })
}

#[no_mangle]
pub extern "system" fn Java_com_nukuhack_image_NativeTex_encodeDds<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    rgba: JByteArray<'l>,
    width: jint,
    height: jint,
    target: jint,
    mips: jboolean,
) -> jni::sys::jbyteArray {
    guarded(&mut env, std::ptr::null_mut(), |env| {
        let t = Target::from_id(target)
            .ok_or_else(|| crate::TexError::msg(format!("unknown target format {target}")))?;
        if width <= 0 || height <= 0 {
            return Err(crate::TexError::msg("invalid image size"));
        }
        let px = env.convert_byte_array(&rgba).map_err(jerr)?;
        let out = codec::encode_dds(&px, width as u32, height as u32, t, mips != 0)?;
        Ok(env.byte_array_from_slice(&out).map_err(jerr)?.into_raw())
    })
}

fn opt_string(env: &mut JNIEnv, s: &JString) -> crate::Result<Option<String>> {
    if s.is_null() {
        return Ok(None);
    }
    let v: String = env.get_string(s).map_err(jerr)?.into();
    Ok(if v.is_empty() { None } else { Some(v) })
}

/// flags: bit0 = save raw DDS, bit1 = separate gloss, bit2 = delete sources.
#[no_mangle]
pub extern "system" fn Java_com_nukuhack_image_NativeTex_convertKcd<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    input: JString<'l>,
    out_dir: JString<'l>,
    out_file: JString<'l>,
    flags: jint,
) -> jobjectArray {
    guarded(&mut env, std::ptr::null_mut(), |env| {
        let input =
            opt_string(env, &input)?.ok_or_else(|| crate::TexError::msg("no input path"))?;
        let opts = Options {
            save_raw_dds: flags & 1 != 0,
            separate_gloss: flags & 2 != 0,
            delete_sources: flags & 4 != 0,
            output_dir: opt_string(env, &out_dir)?.map(PathBuf::from),
            output_file: opt_string(env, &out_file)?.map(PathBuf::from),
        };
        let files = convert::convert(&PathBuf::from(input), &opts)?;
        let cls = env.find_class("java/lang/String").map_err(jerr)?;
        let empty = env.new_string("").map_err(jerr)?;
        let arr: JObjectArray = env
            .new_object_array(files.len() as i32, cls, empty)
            .map_err(jerr)?;
        for (i, f) in files.iter().enumerate() {
            let s = env.new_string(f.to_string_lossy()).map_err(jerr)?;
            env.set_object_array_element(&arr, i as i32, s)
                .map_err(jerr)?;
        }
        Ok(arr.into_raw())
    })
}
