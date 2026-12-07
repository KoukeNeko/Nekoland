mod implicit;

use std::fmt::Write;

pub use implicit::*;

// define constants
/// No alpha shader define
pub const NO_ALPHA: &str = "NO_ALPHA";
/// External texture shader define
pub const EXTERNAL: &str = "EXTERNAL";
/// Debug flags shader define
pub const DEBUG_FLAGS: &str = "DEBUG_FLAGS";

use super::*;

/// Compiles a shader variant.
///
/// # Safety
///
/// You must call this only when it is safe to compile shaders with GL.
pub unsafe fn compile_shader(
    gl: &ffi::Gles2,
    variant: ffi::types::GLuint,
    src: &str,
) -> Result<ffi::types::GLuint, GlesError> {
    let shader = gl.CreateShader(variant);
    if shader == 0 {
        return Err(GlesError::CreateShaderObject);
    }

    gl.ShaderSource(
        shader,
        1,
        &src.as_ptr() as *const *const u8 as *const *const ffi::types::GLchar,
        &(src.len() as i32) as *const _,
    );
    gl.CompileShader(shader);

    let mut status = ffi::FALSE as i32;
    gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut status as *mut _);
    if status == ffi::FALSE as i32 {
        let mut max_len = 0;
        gl.GetShaderiv(shader, ffi::INFO_LOG_LENGTH, &mut max_len as *mut _);

        let mut error = Vec::with_capacity(max_len as usize);
        let mut len = 0;
        gl.GetShaderInfoLog(
            shader,
            max_len as _,
            &mut len as *mut _,
            error.as_mut_ptr() as *mut _,
        );
        error.set_len(len as usize);

        error!(
            "[GL] {}",
            std::str::from_utf8(&error).unwrap_or("<Error Message no utf8>")
        );

        gl.DeleteShader(shader);
        return Err(GlesError::ShaderCompileError);
    }

    Ok(shader)
}

/// Compiles and links a shader program.
///
/// # Safety
///
/// You must call this only when it is safe to compile and link shaders with GL.
pub unsafe fn link_program(
    gl: &ffi::Gles2,
    vert_src: &str,
    frag_src: &str,
) -> Result<ffi::types::GLuint, GlesError> {
    let vert = compile_shader(gl, ffi::VERTEX_SHADER, vert_src)?;
    let frag = compile_shader(gl, ffi::FRAGMENT_SHADER, frag_src)?;
    let program = gl.CreateProgram();
    gl.AttachShader(program, vert);
    gl.AttachShader(program, frag);
    gl.LinkProgram(program);
    gl.DetachShader(program, vert);
    gl.DetachShader(program, frag);
    gl.DeleteShader(vert);
    gl.DeleteShader(frag);

    let mut status = ffi::FALSE as i32;
    gl.GetProgramiv(program, ffi::LINK_STATUS, &mut status as *mut _);
    if status == ffi::FALSE as i32 {
        let mut max_len = 0;
        gl.GetProgramiv(program, ffi::INFO_LOG_LENGTH, &mut max_len as *mut _);

        let mut error = Vec::with_capacity(max_len as usize);
        let mut len = 0;
        gl.GetProgramInfoLog(
            program,
            max_len as _,
            &mut len as *mut _,
            error.as_mut_ptr() as *mut _,
        );
        error.set_len(len as usize);

        error!(
            "[GL] {}",
            std::str::from_utf8(&error).unwrap_or("<Error Message no utf8>")
        );

        gl.DeleteProgram(program);
        return Err(GlesError::ProgramLinkError);
    }

    Ok(program)
}

/// Links one variant of a texture shader: `src` with `defines`, and with the debug flags'
/// when `debug`.
pub(super) unsafe fn texture_variant(
    gl: &ffi::Gles2,
    src: &str,
    defines: &[&str],
    debug: bool,
    additional_uniforms: &[(String, UniformType)],
) -> Result<GlesTexProgramVariant, GlesError> {
    let defines = defines.iter().chain(debug.then_some(&shaders::DEBUG_FLAGS));
    let shader = src.replace(
        "//_DEFINES_",
        &defines.fold(String::new(), |mut shader, define| {
            let _ = writeln!(&mut shader, "#define {define}");
            shader
        }),
    );
    let program = unsafe { link_program(gl, shaders::VERTEX_SHADER, &shader)? };
    let location = |name: &std::ffi::CStr| unsafe {
        gl.GetUniformLocation(program, name.as_ptr() as *const ffi::types::GLchar)
    };
    let attribute = |name: &std::ffi::CStr| unsafe {
        gl.GetAttribLocation(program, name.as_ptr() as *const ffi::types::GLchar)
    };
    Ok(GlesTexProgramVariant {
        program: GlesTexProgramInternal {
            program,
            uniform_tex: location(c"tex"),
            uniform_matrix: location(c"matrix"),
            uniform_tex_matrix: location(c"tex_matrix"),
            uniform_alpha: location(c"alpha"),
            attrib_vert: attribute(c"vert"),
            attrib_vert_position: attribute(c"vert_position"),
            additional_uniforms: additional_uniforms
                .iter()
                .map(|(name, type_)| {
                    let c_name = CString::new(name.as_bytes()).expect("Interior null in name");
                    let desc = UniformDesc {
                        location: location(&c_name),
                        type_: *type_,
                    };
                    (name.clone(), desc)
                })
                .collect(),
        },
        // debug flags; not there, -1, in a variant without them
        uniform_tint: location(c"tint"),
    })
}

pub(super) unsafe fn texture_program(
    gl: &ffi::Gles2,
    src: &str,
    additional_uniforms: &[UniformName<'_>],
    destruction_callback_sender: Sender<CleanupResource>,
) -> Result<GlesTexProgram, GlesError> {
    let program = GlesTexProgram(Arc::new(GlesTexProgramInner {
        variants: Default::default(),
        src: src.to_owned(),
        additional_uniforms: additional_uniforms
            .iter()
            .map(|uniform| (uniform.name.clone().into_owned(), uniform.type_))
            .collect(),
        destruction_callback_sender,
    }));
    // Nekoland: the other five variants are linked when something is first drawn with them.
    // Linked here, as upstream does, each texture shader held six programs, most never
    // drawn with: on a software GL, where a program is compiled code kept in memory, some
    // megabyte each. This one is linked now, so a shader that does not compile says so here.
    program.variant_for_format(gl, Some(ffi::RGBA), true, false)?;
    Ok(program)
}

pub(super) unsafe fn solid_program(gl: &ffi::Gles2) -> Result<GlesSolidProgram, GlesError> {
    let program = link_program(gl, shaders::VERTEX_SHADER_SOLID, shaders::FRAGMENT_SHADER_SOLID)?;

    let matrix = c"matrix";
    let color = c"color";
    let vert = c"vert";
    let position = c"position";

    Ok(GlesSolidProgram {
        program,
        uniform_matrix: gl.GetUniformLocation(program, matrix.as_ptr() as *const ffi::types::GLchar),
        uniform_color: gl.GetUniformLocation(program, color.as_ptr() as *const ffi::types::GLchar),
        attrib_vert: gl.GetAttribLocation(program, vert.as_ptr() as *const ffi::types::GLchar),
        attrib_position: gl.GetAttribLocation(program, position.as_ptr() as *const ffi::types::GLchar),
    })
}
