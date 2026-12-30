//! The CPU runtime shared by YuNet and Conv-TasNet. The C API comes from sherpa-onnx's static library.

use ort_sys::{
    ONNXTensorElementDataType, OrtAllocatorType, OrtApi, OrtApiBase, OrtEnv, OrtGetApiBase, OrtLoggingLevel, OrtMemType, OrtMemoryInfo,
    OrtSession, OrtSessionOptions, OrtStatusPtr, OrtValue,
};
use std::{
    ffi::{c_void, CStr},
    ptr,
};

pub struct Session {
    api: &'static OrtApi,
    env: *mut OrtEnv,
    session: *mut OrtSession,
    memory: *mut OrtMemoryInfo,
}

/// The first version of the C API that has everything used here (1.17). A newer runtime serves it as it is.
const API_VERSION: u32 = 17;

/// The text of a status, and the status released.
unsafe fn check(api: &OrtApi, status: OrtStatusPtr) -> Result<(), String> {
    if status.0.is_null() {
        return Ok(());
    }
    let text = CStr::from_ptr((api.GetErrorMessage)(status.0)).to_string_lossy().into_owned();
    (api.ReleaseStatus)(status.0);
    Err(text)
}

impl Session {
    /// Loads the model, whose bytes the caller read from its descriptor.
    pub fn load(model: &[u8], threads: i32) -> Result<Self, String> {
        // SAFETY: calls into onnxruntime with pointers that live through each call; every status is checked.
        unsafe {
            let base: *const OrtApiBase = OrtGetApiBase();
            if base.is_null() {
                return Err("no api".into());
            }
            let api = ((*base).GetApi)(API_VERSION);
            if api.is_null() {
                return Err("api version".into());
            }
            let api: &'static OrtApi = &*api;
            let mut env = ptr::null_mut();
            check(api, (api.CreateEnv)(OrtLoggingLevel::ORT_LOGGING_LEVEL_ERROR, c"meetings".as_ptr(), &mut env))?;
            let mut options: *mut OrtSessionOptions = ptr::null_mut();
            if let Err(error) = check(api, (api.CreateSessionOptions)(&mut options)) {
                (api.ReleaseEnv)(env);
                return Err(error);
            }
            let mut session = ptr::null_mut();
            let created = check(api, (api.SetIntraOpNumThreads)(options, threads))
                .and_then(|()| check(api, (api.CreateSessionFromArray)(env, model.as_ptr().cast::<c_void>(), model.len(), options, &mut session)));
            (api.ReleaseSessionOptions)(options);
            if let Err(error) = created {
                (api.ReleaseEnv)(env);
                return Err(error);
            }
            let mut memory = ptr::null_mut();
            if let Err(error) = check(api, (api.CreateCpuMemoryInfo)(OrtAllocatorType::OrtArenaAllocator, OrtMemType::OrtMemTypeDefault, &mut memory)) {
                (api.ReleaseSession)(session);
                (api.ReleaseEnv)(env);
                return Err(error);
            }
            Ok(Self { api, env, session, memory })
        }
    }

    /// Both models have known output shapes. Supply those buffers so the runtime checks their shape
    /// and type before writing, and Rust never interprets memory returned by the model as a slice.
    pub fn run<const N: usize>(
        &mut self, name: &CStr, shape: &[i64], samples: &mut [f32], outputs: [(&CStr, [usize; 3]); N],
    ) -> Result<[Vec<f32>; N], String> {
        let api = self.api;
        let names = outputs.map(|(name, _)| name.as_ptr());
        let mut buffers = outputs.map(|(_, dims)| vec![0.0; dims.iter().product()]);
        // SAFETY: each tensor borrows a distinct buffer through the synchronous Run. Release every
        // handle created, including those made before a later tensor or the inference failed.
        unsafe {
            let tensor = |data: &mut [f32], dims: &[i64], value: &mut *mut OrtValue| {
                check(api, (api.CreateTensorWithDataAsOrtValue)(
                    self.memory, data.as_mut_ptr().cast(), std::mem::size_of_val(data), dims.as_ptr(), dims.len(),
                    ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT, value,
                ))
            };
            let mut input = ptr::null_mut();
            tensor(samples, shape, &mut input)?;
            let mut values = [ptr::null_mut(); N];
            let run = (|| {
                for (i, (_, dims)) in outputs.iter().enumerate() {
                    tensor(&mut buffers[i], &dims.map(|n| n as i64), &mut values[i])?;
                }
                check(api, (api.Run)(self.session, ptr::null(), [name.as_ptr()].as_ptr(), [input.cast_const()].as_ptr(), 1, names.as_ptr(), N, values.as_mut_ptr()))
            })();
            (api.ReleaseValue)(input);
            for value in values {
                if !value.is_null() {
                    (api.ReleaseValue)(value);
                }
            }
            run?;
        }
        Ok(buffers)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: each handle was made by `load` and is released once.
        unsafe {
            (self.api.ReleaseMemoryInfo)(self.memory);
            (self.api.ReleaseSession)(self.session);
            (self.api.ReleaseEnv)(self.env);
        }
    }
}
