//! Loop 11 (Team S) — shader patches: an onBeforeCompile-style
//! mechanism so agents can patch shaders without editing engine source.
//!
//! A patch is one `[shader-patch]` TOML table per scene: a hook name, a
//! WGSL snippet, and up to 8 declared scalar uniforms. At parse time the
//! snippet is validated (banned words, then a real naga WGSL
//! compile-check inside a wrapper with the same names in scope); at
//! render time the snippet is spliced into a generated copy of the
//! target shader and the render runs that copy. No patch = no generated
//! file, no changed pipeline, bit-identical renders.
//!
//! Hooks (small and explicit — see docs/mechanisms.md §"Shader patches"):
//! * `toon.fragment_color` — toon style only. Spliced into
//!   `assets/shaders/toon.wesl` `fragment()` just before the final
//!   `return`, after fog: the snippet sees the finished fragment colour.
//! * `flat.fragment_color` — flat style only. Same splice in
//!   `assets/shaders/flat.wesl`.
//! * `post.color` — any style (this is the PBR-compatible hook: Bevy
//!   owns the PBR shader, so there is no PBR fragment hook). A
//!   fullscreen pass after tonemapping + blit (after film grain, so it
//!   sees the final display image); the snippet sees the colour in
//!   LINEAR space (the sRGB-decoded tonemapped frame — see the docs for
//!   the display-space conversion).
//!
//! Snippet contract (enforced, never silently ignored):
//! * Straight-line WGSL statements. The snippet may read `color`
//!   (`vec3<f32>`, the colour to transform), `patch_frame` (`f32`, the
//!   frame index), its declared uniforms (each a `let f32`), and —
//!   material hooks only — `in` (`VertexOutput`: `position`,
//!   `world_position`, `world_normal`, `uv`), `material` (the style's
//!   params struct), and `view` (`world_position`, `exposure`,
//!   `viewport`); the post hook also sees `uv` (`vec2<f32>`).
//! * The snippet may assign only to `color` and its own locals. Its
//!   own locals may be declared with either `let` or plain `var`
//!   (both are ordinary function-scope locals); only `var<...>`
//!   address-space annotations are a hard error. It may
//!   NOT declare functions/structs, loop, return, discard, sample
//!   textures, take derivatives, or mention wall-clock time or
//!   randomness: `time`, `clock`, `random`, `rand`, `now`, `date` are
//!   hard errors naming the word, and any use of an undeclared uniform
//!   is a hard error naming it (the naga check reports it as an
//!   unknown identifier).
//! * Determinism: a patch is a pure function of the frame index and its
//!   declared uniforms. The frame index reaches the shader through the
//!   engine's `FrameTick` — the only clock — never wall-clock time.
//!   Uniform values are fixed for the render.
//!
//! NO-GOs (documented, not dropped — see the loop-11 verdict note):
//! * Vertex-transform hook: toon/flat use Bevy's default mesh vertex
//!   shader; a custom vertex stage would need a new material vertex
//!   shader + pipeline key per style. Out of scope for this round.
//! * PBR fragment hook: Bevy owns `pbr.wesl`; forking it is out of
//!   scope. `post.color` is the PBR-compatible hook.
//! * Pre-lighting splice (inside the cel/Lambert computation): the
//!   fragment-colour hook already covers colour grading, tinting and
//!   frame-driven effects; a pre-lighting point would need per-style
//!   intermediate names in the contract. Future hook candidate.
//!
//! How the splice stays inert without a patch: the base shaders
//! (`toon.wesl` / `flat.wesl`) are never edited; the patched copy lives
//! in `assets/shaders/generated/` (gitignored, deterministic filename
//! from a hash of hook + code + uniform names) and the material's
//! `fragment_shader()` returns the patched path only when the
//! process-wide static for this render names it (set in
//! [`prepare_patch`], cleared at the top of every `run_unified`).
//! The material uniform structs gain three trailing `vec4` fields
//! (`patch_a/b/c`: frame index + up to 8 uniform slots) — appended
//! last, so the layout of every existing field is unchanged, and the
//! base shaders simply never declare them. A per-frame system writes
//! the frame index + uniform values into every toon/flat material
//! asset (material hooks only; the post hook's values travel through
//! its own uniform buffer, written from `RenderFrameTick` like grain).

use bevy::prelude::*;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

/// Maximum declared uniforms per patch (packed into `patch_a/b/c`:
/// frame + 8 slots = 9 floats over 3 vec4s).
pub const MAX_UNIFORMS: usize = 8;
/// Maximum snippet length in bytes (a patch is a colour transform,
/// not a shader file).
pub const MAX_CODE_LEN: usize = 4096;

/// The three hook points, by their TOML name.
pub const KNOWN_HOOKS: [&str; 3] = ["toon.fragment_color", "flat.fragment_color", "post.color"];

/// A resolved, validated shader patch (one `[shader-patch]` table).
#[derive(Clone, Debug)]
pub struct ShaderPatch {
    pub hook: ShaderPatchHook,
    /// The snippet text, exactly as authored (trimmed of surrounding
    /// blank lines).
    pub code: String,
    /// Declared uniforms in TOML order (BTreeMap = alphabetical, so
    /// slot assignment is deterministic across parses).
    pub uniforms: Vec<(String, f32)>,
}

/// Which hook a patch targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderPatchHook {
    ToonFragmentColor,
    FlatFragmentColor,
    PostColor,
}

impl ShaderPatchHook {
    pub fn name(&self) -> &'static str {
        match self {
            ShaderPatchHook::ToonFragmentColor => "toon.fragment_color",
            ShaderPatchHook::FlatFragmentColor => "flat.fragment_color",
            ShaderPatchHook::PostColor => "post.color",
        }
    }

    /// The style the hook requires (`None` = any style).
    pub fn requires_style(&self) -> Option<&'static str> {
        match self {
            ShaderPatchHook::ToonFragmentColor => Some("toon"),
            ShaderPatchHook::FlatFragmentColor => Some("flat"),
            ShaderPatchHook::PostColor => None,
        }
    }

    /// True for the two material-fragment hooks (uniforms ride in the
    /// material uniform block and are updated per frame by
    /// [`apply_patch_frame`]); false for the post hook (own buffer).
    pub fn is_material_hook(&self) -> bool {
        !matches!(self, ShaderPatchHook::PostColor)
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "toon.fragment_color" => Some(ShaderPatchHook::ToonFragmentColor),
            "flat.fragment_color" => Some(ShaderPatchHook::FlatFragmentColor),
            "post.color" => Some(ShaderPatchHook::PostColor),
            _ => None,
        }
    }
}

impl ShaderPatch {
    /// Uniform values as a fixed 8-slot array (undeclared slots are 0).
    pub fn uniform_values(&self) -> [f32; MAX_UNIFORMS] {
        let mut out = [0.0f32; MAX_UNIFORMS];
        for (i, (_, v)) in self.uniforms.iter().enumerate() {
            out[i] = *v;
        }
        out
    }

    /// Pack frame index + uniform values into the three trailing
    /// `patch_a/b/c` vec4s of the material uniform block:
    /// `a = (frame, u0, u1, u2)`, `b = (u3, u4, u5, u6)`, `c = (u7, 0, 0, 0)`.
    pub fn pack_material(&self, frame: u32) -> (Vec4, Vec4, Vec4) {
        let u = self.uniform_values();
        (
            Vec4::new(frame as f32, u[0], u[1], u[2]),
            Vec4::new(u[3], u[4], u[5], u[6]),
            Vec4::new(u[7], 0.0, 0.0, 0.0),
        )
    }

    /// WGSL expression for uniform slot `i` inside a material shader.
    fn material_slot_expr(i: usize) -> &'static str {
        const SLOTS: [&str; MAX_UNIFORMS] = [
            "material.patch_a.y",
            "material.patch_a.z",
            "material.patch_a.w",
            "material.patch_b.x",
            "material.patch_b.y",
            "material.patch_b.z",
            "material.patch_b.w",
            "material.patch_c.x",
        ];
        SLOTS[i]
    }

    /// WGSL expression for uniform slot `i` inside the post shader.
    fn post_slot_expr(i: usize) -> &'static str {
        const SLOTS: [&str; MAX_UNIFORMS] = [
            "uniforms.u0",
            "uniforms.u1",
            "uniforms.u2",
            "uniforms.u3",
            "uniforms.u4",
            "uniforms.u5",
            "uniforms.u6",
            "uniforms.u7",
        ];
        SLOTS[i]
    }

    /// The `let` prelude emitted before the snippet in a generated
    /// shader: `patch_frame` + one `let` per declared uniform.
    fn prelude(&self) -> String {
        let mut out = String::new();
        match self.hook {
            ShaderPatchHook::ToonFragmentColor | ShaderPatchHook::FlatFragmentColor => {
                out.push_str("    let patch_frame: f32 = material.patch_a.x;\n");
                for (i, (name, _)) in self.uniforms.iter().enumerate() {
                    out.push_str(&format!(
                        "    let {name}: f32 = {};\n",
                        Self::material_slot_expr(i)
                    ));
                }
            }
            ShaderPatchHook::PostColor => {
                out.push_str("    let patch_frame: f32 = f32(uniforms.frame);\n");
                out.push_str("    let uv: vec2<f32> = in.uv;\n");
                for (i, (name, _)) in self.uniforms.iter().enumerate() {
                    out.push_str(&format!(
                        "    let {name}: f32 = {};\n",
                        Self::post_slot_expr(i)
                    ));
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// Words that may never appear as an identifier in a snippet. Each is
/// a hard error naming the word: wall-clock time / unseeded randomness
/// (`time`, `clock`, `random`, `rand`, `now`, `date`), texture access
/// (snippets are pure colour math), fragment-only builtins the
/// validation wrapper cannot model (`discard`, derivatives), and
/// control flow / declarations (snippets are straight-line statements).
const BANNED_IDENTIFIERS: &[&str] = &[
    "time", "clock", "random", "rand", "now", "date", "datetime", "discard", "dpdx", "dpdy",
    "fwidth", "texturesample", "textureload", "texturestore", "texturedimensions",
    "texturesamplebias", "texturesamplelevel", "texturesamplecompare",
    "texturesamplecomparelevel", "return", "break", "continue", "for", "while", "loop", "switch",
    "fn", "struct", "import", "enable", "alias", "override", "const_assert",
];

/// Names a declared uniform may not take: the snippet context bindings
/// (`color`, `patch_frame`, `in`, `material`, `view`, `uv`), WGSL
/// keywords, and the predeclared type names. Anything else that would
/// collide (e.g. a local in the target shader) is caught by the naga
/// check, which reports the duplicate declaration.
const RESERVED_UNIFORM_NAMES: &[&str] = &[
    "color", "patch_frame", "in", "material", "view", "uv", "alias", "break", "case", "const",
    "const_assert", "continue", "continuing", "default", "diagnostic", "discard", "else",
    "enable", "false", "fn", "for", "if", "let", "loop", "override", "return", "struct",
    "switch", "true", "var", "while", "vec2", "vec3", "vec4", "ivec2", "ivec3", "ivec4",
    "uvec2", "uvec3", "uvec4", "mat2x2", "mat3x3", "mat4x4", "f32", "i32", "u32", "bool",
    "array", "sampler", "texture_2d",
];

fn err(prefix: &str, msg: String) -> String {
    format!("shader-patch: {prefix}: {msg}")
}

/// Strip `//` line comments and `/* */` block comments so the banned
/// scan cannot be fooled by (or trip over) commented-out words.
fn strip_comments(code: &str) -> String {
    let bytes = code.as_bytes();
    let mut out = String::with_capacity(code.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

/// The banned-identifier scan over the comment-stripped snippet.
/// Also rejects `@` (no attributes / preprocessor in snippets) and
/// `var<...>` (no address-space annotations).
fn check_banned(code: &str) -> Result<(), String> {
    let stripped = strip_comments(code);
    if stripped.contains('@') {
        return Err(err(
            "banned syntax",
            "snippets may not contain '@' (no attributes or preprocessor directives)".to_string(),
        ));
    }
    let bytes = stripped.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &stripped[start..i];
            if BANNED_IDENTIFIERS.contains(&ident.to_ascii_lowercase().as_str()) {
                return Err(err(
                    "banned identifier",
                    format!(
                        "{ident:?} is not allowed in a shader patch (patches are pure functions of the frame index and declared uniforms — no time, no randomness, no texture access, no control flow, no declarations)"
                    ),
                ));
            }
            if ident == "var" {
                // `var<...>` address-space annotation.
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'<' {
                    return Err(err(
                        "banned syntax",
                        "snippets may not declare address-space variables (`var<...>`); use `let` / `var` locals only".to_string(),
                    ));
                }
            }
        } else {
            i += 1;
        }
    }
    Ok(())
}

fn valid_uniform_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let ok = !name.is_empty()
        && name.len() <= 64
        && chars
            .next()
            .map(|c| c.is_ascii_alphabetic() || c == '_')
            .unwrap_or(false)
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ok {
        return Err(err(
            "bad uniform name",
            format!(
                "{name:?} is not a valid WGSL identifier (letters, digits, '_' — must not start with a digit)"
            ),
        ));
    }
    if RESERVED_UNIFORM_NAMES.contains(&name) {
        return Err(err(
            "reserved uniform name",
            format!(
                "{name:?} is reserved (it names a snippet input — `color`, `patch_frame`, `in`, `material`, `view`, `uv` — or a WGSL keyword/type); pick another uniform name"
            ),
        ));
    }
    Ok(())
}

/// Validate a patch's hook, code and already-converted uniform values
/// against a scene style. This is the single validation entry point:
/// the scene loader, the MCP `validate_shader_patch` tool and
/// [`prepare_patch`] all funnel through it, so a patch that renders
/// and a patch that validates can never disagree.
pub fn validate_patch(
    hook: &str,
    code: &str,
    uniforms: &[(String, f32)],
    style: &str,
) -> Result<ShaderPatch, String> {
    let hook = ShaderPatchHook::from_name(hook).ok_or_else(|| {
        err(
            "unknown hook",
            format!(
                "{hook:?} is not a shader-patch hook; known hooks: {}",
                KNOWN_HOOKS.join(", ")
            ),
        )
    })?;
    if let Some(want) = hook.requires_style() {
        if style != want {
            return Err(err(
                "hook/style mismatch",
                format!(
                    "hook {:?} only applies to style {:?}, but this scene uses style {:?} (use post.color for a style-independent patch)",
                    hook.name(),
                    want,
                    style
                ),
            ));
        }
    }
    let code = code.trim();
    if code.is_empty() {
        return Err(err(
            "empty code",
            "code must not be empty (an empty patch would be a silent no-op)".to_string(),
        ));
    }
    if code.len() > MAX_CODE_LEN {
        return Err(err(
            "code too long",
            format!(
                "code is {} bytes, max {MAX_CODE_LEN} (a patch is a colour transform, not a shader file)",
                code.len()
            ),
        ));
    }
    if uniforms.len() > MAX_UNIFORMS {
        return Err(err(
            "too many uniforms",
            format!(
                "got {} uniforms, max {MAX_UNIFORMS}",
                uniforms.len()
            ),
        ));
    }
    for (name, value) in uniforms {
        valid_uniform_name(name)?;
        if !value.is_finite() {
            return Err(err(
                "non-finite uniform",
                format!("uniform {name:?} must be finite, got {value}"),
            ));
        }
    }
    check_banned(code)?;
    let patch = ShaderPatch {
        hook,
        code: code.to_string(),
        uniforms: uniforms.to_vec(),
    };
    validate_snippet_wgsl(&patch)?;
    Ok(patch)
}

/// Compile-check the snippet as WGSL with naga, inside a synthetic
/// wrapper that declares exactly the names the real splice puts in
/// scope. An undeclared uniform (or any other unknown identifier, wrong
/// type, or assignment to a read-only binding) fails here with naga's
/// message — before any GPU work runs, so it can never become a silent
/// no-op render.
fn validate_snippet_wgsl(patch: &ShaderPatch) -> Result<(), String> {
    let uniform_names: Vec<&str> = patch.uniforms.iter().map(|(n, _)| n.as_str()).collect();
    let lets: String = uniform_names
        .iter()
        .map(|n| format!("    let {n}: f32 = 0.0;\n"))
        .collect();
    let source = match patch.hook {
        ShaderPatchHook::ToonFragmentColor | ShaderPatchHook::FlatFragmentColor => {
            let material_struct = match patch.hook {
                ShaderPatchHook::ToonFragmentColor => "PatchToonMaterial",
                _ => "PatchFlatMaterial",
            };
            let fields = match patch.hook {
                ShaderPatchHook::ToonFragmentColor => {
                    "    base_color: vec4<f32>,\n    mid_color: vec4<f32>,\n    shadow_color: vec4<f32>,\n    rim_color: vec4<f32>,\n    light_dir_and_spec: vec4<f32>,\n    band_params: vec4<f32>,\n    emissive: vec4<f32>,\n    ambient: vec4<f32>,\n    emissive_color: vec4<f32>,\n    patch_a: vec4<f32>,\n    patch_b: vec4<f32>,\n    patch_c: vec4<f32>,\n"
                }
                _ => {
                    "    base_color: vec4<f32>,\n    light_dir_and_ambient: vec4<f32>,\n    shade_params: vec4<f32>,\n    ambient: vec4<f32>,\n    emissive_color: vec4<f32>,\n    emissive: vec4<f32>,\n    patch_a: vec4<f32>,\n    patch_b: vec4<f32>,\n    patch_c: vec4<f32>,\n"
                }
            };
            format!(
                "struct PatchVertexOutput {{\n    position: vec4<f32>,\n    world_position: vec4<f32>,\n    world_normal: vec3<f32>,\n    uv: vec2<f32>,\n}}\nstruct {material_struct} {{\n{fields}}}\nstruct PatchView {{\n    world_position: vec3<f32>,\n    exposure: f32,\n    viewport: vec4<f32>,\n}}\nfn director_patch_validate(in: PatchVertexOutput, material: {material_struct}, view: PatchView, patch_frame: f32) -> vec3<f32> {{\n    var color: vec3<f32> = vec3<f32>(0.5);\n{lets}{code}\n    return color;\n}}\n",
                code = patch.code
            )
        }
        ShaderPatchHook::PostColor => {
            format!(
                "fn director_patch_validate(uv: vec2<f32>, patch_frame: f32) -> vec3<f32> {{\n    var color: vec3<f32> = vec3<f32>(0.5);\n{lets}{code}\n    return color;\n}}\n",
                code = patch.code
            )
        }
    };
    let module = naga::front::wgsl::parse_str(&source).map_err(|e| {
        err(
            "WGSL parse error",
            format!(
                "hook {:?}: {}",
                patch.hook.name(),
                e.emit_to_string(&source)
            ),
        )
    })?;
    let mut validator =
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
    validator.validate(&module).map_err(|e| {
        err(
            "WGSL validation error",
            format!(
                "hook {:?}: {}",
                patch.hook.name(),
                e.emit_to_string(&source)
            ),
        )
    })?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Generation (splice the validated snippet into a shader copy)
// ---------------------------------------------------------------------------

/// Extra uniform fields appended to the material params struct in a
/// generated shader (mirrors the three trailing `Vec4` fields on
/// `ToonParams` / `FlatParams`). Appended last so the layout of every
/// existing field is unchanged.
const PATCH_STRUCT_FIELDS: &str = "    // --- DIRECTOR SHADER PATCH (loop 11): patch inputs. x = frame\n    // index (f32); the rest are the declared uniforms in TOML order\n    // (u0..u7), 0 when undeclared. Appended last so the uniform layout\n    // of every existing field is unchanged; the base shader (no patch)\n    // simply never declares them.\n    patch_a: vec4<f32>,\n    patch_b: vec4<f32>,\n    patch_c: vec4<f32>,\n";

/// Deterministic generated-file name from hook + code + uniform names
/// (values live in uniforms, not in the file, so the same patch text
/// always maps to the same file).
pub fn generated_file_name(patch: &ShaderPatch) -> String {
    let mut hasher = Sha256::new();
    hasher.update(patch.hook.name().as_bytes());
    hasher.update(b"\n");
    hasher.update(patch.code.as_bytes());
    hasher.update(b"\n");
    for (name, _) in &patch.uniforms {
        hasher.update(name.as_bytes());
        hasher.update(b",");
    }
    let hash = format!("{:x}", hasher.finalize());
    let stem = match patch.hook {
        ShaderPatchHook::ToonFragmentColor => "toon-patch",
        ShaderPatchHook::FlatFragmentColor => "flat-patch",
        ShaderPatchHook::PostColor => "post-patch",
    };
    format!("{stem}-{}.wesl", &hash[..16])
}

/// Splice a validated material-hook patch into a copy of the base
/// shader text: append the patch uniform fields to the params struct,
/// insert the prelude + snippet before the fragment's final return.
pub fn generate_material_shader(base: &str, patch: &ShaderPatch) -> Result<String, String> {
    debug_assert!(patch.hook.is_material_hook());
    let struct_anchor = match patch.hook {
        ShaderPatchHook::ToonFragmentColor => "    emissive_color: vec4<f32>,\n}",
        ShaderPatchHook::FlatFragmentColor => "    emissive: vec4<f32>,\n}",
        ShaderPatchHook::PostColor => unreachable!(),
    };
    // Fields belong INSIDE the struct, before its closing brace:
    // drop the anchor's trailing `}` from the replacement, append the
    // patch fields, then close the struct again.
    let struct_with_fields = format!(
        "{}{}}}",
        &struct_anchor[..struct_anchor.len() - 1],
        PATCH_STRUCT_FIELDS
    );
    let mut out = match base.split_once(struct_anchor) {
        Some((head, tail)) => format!("{head}{struct_with_fields}{tail}"),
        None => {
            return Err(err(
                "engine error",
                format!(
                    "base shader for hook {:?} has no params-struct anchor (the engine's shader changed under the patcher — refusing to guess)",
                    patch.hook.name()
                ),
            ));
        }
    };
    let return_anchor = "    return vec4<f32>(color, 1.0);\n}";
    let Some(pos) = out.rfind(return_anchor) else {
        return Err(err(
            "engine error",
            format!(
                "base shader for hook {:?} has no fragment-colour return anchor (the engine's shader changed under the patcher — refusing to guess)",
                patch.hook.name()
            ),
        ));
    };
    let block = format!(
        "    // --- DIRECTOR SHADER PATCH: hook {} ---\n    // Snippet contract: straight-line WGSL statements; `color` is the\n    // fragment colour (linear, post-fog); `patch_frame` is the frame\n    // index as f32; each declared uniform is a `let` f32 below. The\n    // snippet may read `in` (VertexOutput), `material`, `view`, and may\n    // assign only to `color` and its own locals.\n{}    // (patch code, exactly as authored)\n{}\n    // --- END DIRECTOR SHADER PATCH ---\n",
        patch.hook.name(),
        patch.prelude(),
        patch
            .code
            .lines()
            .map(|l| format!("    {l}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    out.insert_str(pos, &block);
    Ok(out)
}

/// The post-patch fullscreen shader template (modelled on
/// `director_grain.wesl`: same bind group shape, same placement —
/// samples the main texture, writes the out texture). The snippet
/// sees `color` in LINEAR space: `textureSample` on the sRGB-encoded
/// main texture decodes to linear, and the render-target store
/// re-encodes — so an identity snippet is bit-exact, and colour math
/// happens in the physically-correct space. (A display-space round
/// trip through `linear_to_srgb` / `srgb_to_linear` is NOT bit-exact —
/// two transcendentals — so the template deliberately does no
/// conversion; see docs/mechanisms.md for the display-value formula.)
/// `{UNIFORM_LETS}` / `{SNIPPET}` are replaced at generation time.
const POST_TEMPLATE: &str = r#"// Director shader patch (loop 11) — hook post.color. GENERATED FILE:
// do not edit by hand; it is regenerated from the scene's [shader-patch]
// table on every render (deterministic filename, same patch = same file).
// Placement: after tonemapping + blit, after film grain — the LAST pass,
// so the snippet sees the final frame. Snippet contract: straight-line
// WGSL statements; `color` is the frame colour in LINEAR space,
// `patch_frame` is the frame index as f32, `uv` is the fragment uv,
// each declared uniform is a `let` f32 below. Assign only to `color`
// and your own locals.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

// Must mirror `post::DirectorPatchPostUniform` field-for-field.
struct DirectorPatchPostUniform {
    frame: u32,
    u0: f32,
    u1: f32,
    u2: f32,
    u3: f32,
    u4: f32,
    u5: f32,
    u6: f32,
    u7: f32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
}

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var<uniform> uniforms: DirectorPatchPostUniform;

@fragment
fn fragment_main(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let sampled = textureSample(source_texture, source_sampler, in.uv);
    var color: vec3<f32> = sampled.rgb;
    // (patch prelude: patch_frame, uv, declared uniforms)
/*__UNIFORM_LETS__*/
    // (patch code, exactly as authored)
/*__SNIPPET__*/
    return vec4<f32>(color, sampled.a);
}
"#;

/// Fill the post template with a validated patch's prelude + snippet.
pub fn generate_post_shader(patch: &ShaderPatch) -> String {
    debug_assert_eq!(patch.hook, ShaderPatchHook::PostColor);
    let snippet: String = patch
        .code
        .lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    POST_TEMPLATE
        .replacen("/*__UNIFORM_LETS__*/", &patch.prelude(), 1)
        .replacen("/*__SNIPPET__*/", &snippet, 1)
}

// ---------------------------------------------------------------------------
// Process-wide patch state (set per render, cleared per render)
// ---------------------------------------------------------------------------

/// Patched toon shader path (asset-relative, e.g.
/// `shaders/generated/toon-patch-<hash>.wesl`), or `None` for the base
/// shader. Read by `ToonMaterial::fragment_shader()`.
static PATCHED_TOON_SHADER: RwLock<Option<String>> = RwLock::new(None);
/// Patched flat shader path, or `None` for the base shader.
static PATCHED_FLAT_SHADER: RwLock<Option<String>> = RwLock::new(None);
/// Generated post-patch shader path, or `None` when no post patch is
/// active. Read by `DirectorPostPlugin` / `init_director_post`.
static POST_PATCH_SHADER: RwLock<Option<String>> = RwLock::new(None);

/// Post-patch pass drew flag (loop 12, gaps — watchdog): set by
/// `post::director_shader_patch` after a successful draw of the post
/// pass, read by the main world's `save_captured_frames` after each
/// saved frame. A process-wide `AtomicBool` (the same idiom as the
/// patch statics above): the render world and the main world are in
/// the same process, and the image channel's send/receive orders the
/// write before the read — the flag is set during the render of frame
/// N and read when frame N's buffer is saved.
static POST_PATCH_DREW: AtomicBool = AtomicBool::new(false);

/// Record that the post pass drew this frame (called after the draw).
pub fn mark_post_patch_drew() {
    POST_PATCH_DREW.store(true, Ordering::SeqCst);
}

/// Whether the post pass drew the frame currently being saved.
pub fn post_patch_drew() -> bool {
    POST_PATCH_DREW.load(Ordering::SeqCst)
}

/// Clear the drew flag (called after every watchdog check, so each
/// saved frame is judged on its own render, and at the top of every
/// `run_unified` via [`reset_patch_state`]).
pub fn reset_post_patch_drew() {
    POST_PATCH_DREW.store(false, Ordering::SeqCst);
}

pub fn patched_toon_shader() -> Option<String> {
    PATCHED_TOON_SHADER.read().unwrap().clone()
}

pub fn patched_flat_shader() -> Option<String> {
    PATCHED_FLAT_SHADER.read().unwrap().clone()
}

pub fn post_patch_shader() -> Option<String> {
    POST_PATCH_SHADER.read().unwrap().clone()
}

/// Clear all patch state. Called at the top of every `run_unified`
/// (the MCP server reuses one process across renders, so state must
/// never leak from one render into the next).
pub fn reset_patch_state() {
    *PATCHED_TOON_SHADER.write().unwrap() = None;
    *PATCHED_FLAT_SHADER.write().unwrap() = None;
    *POST_PATCH_SHADER.write().unwrap() = None;
    reset_post_patch_drew();
}

/// Project root for generated shaders: `CARGO_MANIFEST_DIR` when set
/// (cargo / the MCP server under cargo), else the working directory
/// when it holds `assets/`, else the binary's project root (the same
/// rule as `main::bootstrap_asset_root`). The engine already assumes
/// the working directory is the project root for file-based assets
/// (the toon/flat shaders load the same way).
pub fn asset_root() -> PathBuf {
    if let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let p = PathBuf::from(dir);
        if p.join("assets").is_dir() {
            return p;
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("assets").is_dir() {
            return cwd;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(root) = exe.ancestors().nth(3) {
            if root.join("assets").is_dir() {
                return root.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Validate (again — `convert` already validated at parse time; this
/// is defence in depth for the MCP override path), generate the
/// patched shader file, and arm the process-wide statics for this
/// render. Called from `run_unified` for scene-file renders, before
/// the App is built. Returns the parse-style error string on failure;
/// the caller turns it into a non-zero exit (CLI) / failed tool call
/// (MCP) — never a silent unpatched render.
pub fn prepare_patch(parsed: &crate::scene_file::ParsedScene) -> Result<(), String> {
    reset_patch_state();
    let Some(patch) = &parsed.shader_patch else {
        return Ok(());
    };
    // Re-validate against this scene's style (cheap; keeps the MCP
    // override path honest even if it ever bypasses `convert`).
    let patch = validate_patch(
        patch.hook.name(),
        &patch.code,
        &patch.uniforms,
        &parsed.style_name,
    )?;
    let root = asset_root();
    let gen_dir = root.join("assets").join("shaders").join("generated");
    std::fs::create_dir_all(&gen_dir).map_err(|e| {
        err(
            "cannot write generated shader",
            format!("{}: {e}", gen_dir.display()),
        )
    })?;
    let file_name = generated_file_name(&patch);
    let rel_path = format!("shaders/generated/{file_name}");
    let out_path = gen_dir.join(&file_name);
    match patch.hook {
        ShaderPatchHook::ToonFragmentColor | ShaderPatchHook::FlatFragmentColor => {
            let base_name = match patch.hook {
                ShaderPatchHook::ToonFragmentColor => "toon.wesl",
                _ => "flat.wesl",
            };
            let base_path = root.join("assets").join("shaders").join(base_name);
            let base = std::fs::read_to_string(&base_path).map_err(|e| {
                err(
                    "cannot read base shader",
                    format!("{}: {e}", base_path.display()),
                )
            })?;
            let generated = generate_material_shader(&base, &patch)?;
            std::fs::write(&out_path, generated).map_err(|e| {
                err(
                    "cannot write generated shader",
                    format!("{}: {e}", out_path.display()),
                )
            })?;
            let slot = match patch.hook {
                ShaderPatchHook::ToonFragmentColor => &PATCHED_TOON_SHADER,
                _ => &PATCHED_FLAT_SHADER,
            };
            *slot.write().unwrap() = Some(rel_path);
        }
        ShaderPatchHook::PostColor => {
            let mut generated = generate_post_shader(&patch);
            // Loop 12 (gaps, test-only): corrupt the generated shader so
            // the post-pipeline readiness watchdog can be exercised on a
            // real run — the same pattern as DIRECTOR_TEST_STALL in
            // headless.rs (test-only env var, never set in normal use).
            // The corruption is invalid WGSL appended after the
            // template: the snippet itself still naga-validates (it is
            // checked before generation), so only the generated file is
            // broken — exactly the "engine changed under the template"
            // failure the watchdog exists for.
            if std::env::var("DIRECTOR_TEST_BREAK_POST_SHADER").is_ok_and(|v| v == "1") {
                generated.push_str("\nthis is not valid WGSL ;;;\n");
            }
            std::fs::write(&out_path, generated).map_err(|e| {
                err(
                    "cannot write generated shader",
                    format!("{}: {e}", out_path.display()),
                )
            })?;
            *POST_PATCH_SHADER.write().unwrap() = Some(rel_path);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Per-frame uniform update (material hooks)
// ---------------------------------------------------------------------------

/// The active material-hook patch for this render: frame index +
/// uniform values, written into every toon/flat material asset once
/// per frame by [`apply_patch_frame`]. Inserted by
/// `setup_scene_file` when the scene has a material-hook patch.
#[derive(Resource, Clone, Debug)]
pub struct ShaderPatchState {
    pub patch: ShaderPatch,
}

/// Write the current frame index + uniform values into every
/// toon/flat material asset. Pure function of `FrameTick` (the
/// engine's only clock) + the fixed uniform values — never wall-clock
/// time. No-op without a material-hook patch (the resource is absent,
/// or the patch is a post hook whose values travel via its own
/// uniform buffer).
pub fn apply_patch_frame(
    tick: Res<crate::headless::FrameTick>,
    patch: Option<Res<ShaderPatchState>>,
    mut toon: ResMut<Assets<crate::style::ToonMaterial>>,
    mut flat: ResMut<Assets<crate::style::FlatMaterial>>,
) {
    let Some(patch) = patch else { return };
    if !patch.patch.hook.is_material_hook() {
        return;
    }
    let (a, b, c) = patch.patch.pack_material(tick.0);
    for (_, material) in toon.iter_mut() {
        material.params.patch_a = a;
        material.params.patch_b = b;
        material.params.patch_c = c;
    }
    for (_, material) in flat.iter_mut() {
        material.params.patch_a = a;
        material.params.patch_b = b;
        material.params.patch_c = c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uniforms(pairs: &[(&str, f32)]) -> Vec<(String, f32)> {
        pairs.iter().map(|(n, v)| (n.to_string(), *v)).collect()
    }

    #[test]
    fn valid_toon_patch_passes() {
        let p = validate_patch(
            "toon.fragment_color",
            "color = mix(color, vec3<f32>(1.0, 0.2, 0.2), tint);",
            &uniforms(&[("tint", 0.5)]),
            "toon",
        );
        assert!(p.is_ok(), "valid patch rejected: {p:?}");
    }

    #[test]
    fn valid_post_patch_with_frame_passes() {
        let p = validate_patch(
            "post.color",
            "color = mix(color, vec3<f32>(1.0, 0.9, 0.2), tint * (0.5 + 0.5 * sin(patch_frame * 0.5)));",
            &uniforms(&[("tint", 0.35)]),
            "pbr",
        );
        assert!(p.is_ok(), "valid post patch rejected: {p:?}");
    }

    #[test]
    fn unknown_hook_names_the_hook() {
        let e = validate_patch("pbr.fragment_color", "color = color;", &[], "pbr").unwrap_err();
        assert!(e.contains("pbr.fragment_color"), "{e}");
        assert!(e.contains("toon.fragment_color"), "{e}");
    }

    #[test]
    fn hook_style_mismatch_names_both() {
        let e = validate_patch("toon.fragment_color", "color = color;", &[], "flat").unwrap_err();
        assert!(e.contains("toon.fragment_color") && e.contains("flat"), "{e}");
    }

    #[test]
    fn banned_time_names_the_word() {
        let e = validate_patch(
            "post.color",
            "color = color * (0.5 + 0.5 * sin(time));",
            &[],
            "pbr",
        )
        .unwrap_err();
        assert!(e.contains("time"), "{e}");
    }

    #[test]
    fn banned_random_names_the_word() {
        let e = validate_patch("post.color", "color = color + vec3<f32>(rand());", &[], "pbr")
            .unwrap_err();
        assert!(e.contains("rand"), "{e}");
    }

    #[test]
    fn undeclared_uniform_is_a_hard_error_naming_it() {
        let e = validate_patch(
            "toon.fragment_color",
            "color = mix(color, vec3<f32>(1.0), strength);",
            &[],
            "toon",
        )
        .unwrap_err();
        assert!(e.contains("strength"), "{e}");
    }

    #[test]
    fn bad_wgsl_type_error_is_a_hard_error() {
        let e = validate_patch("flat.fragment_color", "color = 1.0;", &[], "flat").unwrap_err();
        assert!(e.contains("WGSL"), "{e}");
    }

    #[test]
    fn reserved_uniform_name_rejected() {
        let e = validate_patch(
            "post.color",
            "color = color;",
            &uniforms(&[("color", 0.5)]),
            "pbr",
        )
        .unwrap_err();
        assert!(e.contains("color"), "{e}");
    }

    #[test]
    fn too_many_uniforms_rejected() {
        let u: Vec<(String, f32)> = (0..9).map(|i| (format!("u{i}"), 0.0)).collect();
        let e = validate_patch("post.color", "color = color;", &u, "pbr").unwrap_err();
        assert!(e.contains('9'), "{e}");
    }

    #[test]
    fn var_local_passes() {
        // Loop 12 (gaps): the snippet contract allows plain `var` locals
        // as well as `let` — the docs' colour-space example uses
        // `var aim` / `var lin`. Both are ordinary function-scope
        // locals; only `var<...>` is banned.
        let p = validate_patch(
            "post.color",
            "var aim = vec3<f32>(0.5, 0.2, 0.8);\nvar lin = aim / vec3<f32>(12.92);\ncolor = mix(color, lin, tint);",
            &uniforms(&[("tint", 0.5)]),
            "pbr",
        );
        assert!(p.is_ok(), "plain `var` local rejected: {p:?}");
        let p = validate_patch(
            "toon.fragment_color",
            "var half: vec3<f32> = color * 0.5;\ncolor = half;",
            &[],
            "toon",
        );
        assert!(p.is_ok(), "plain `var` local rejected: {p:?}");
    }

    #[test]
    fn var_address_space_is_a_hard_error() {
        // Loop 12 (gaps): `var<...>` (address-space annotation) is a
        // hard error naming the construct — the only `var` form the
        // contract forbids.
        let e = validate_patch(
            "post.color",
            "var<private> x: f32 = 1.0;\ncolor = color;",
            &[],
            "pbr",
        )
        .unwrap_err();
        assert!(e.contains("var<"), "{e}");
    }

    #[test]
    fn empty_code_rejected() {
        let e = validate_patch("post.color", "  \n ", &[], "pbr").unwrap_err();
        assert!(e.contains("empty"), "{e}");
    }

    #[test]
    fn pack_material_slots() {
        let p = validate_patch(
            "toon.fragment_color",
            "color = color;",
            &uniforms(&[("a", 1.0), ("b", 2.0)]),
            "toon",
        )
        .unwrap();
        let (a, b, c) = p.pack_material(7);
        assert_eq!(a, Vec4::new(7.0, 1.0, 2.0, 0.0));
        assert_eq!(b, Vec4::ZERO);
        assert_eq!(c, Vec4::ZERO);
    }

    #[test]
    fn generated_material_shader_splices() {
        let base = "struct ToonParams {\n    base_color: vec4<f32>,\n    emissive_color: vec4<f32>,\n}\n@fragment\nfn fragment(in: VertexOutput) -> @location(0) vec4<f32> {\n    var color: vec3<f32> = vec3<f32>(1.0);\n    return vec4<f32>(color, 1.0);\n}\n";
        let p = validate_patch(
            "toon.fragment_color",
            "color = color * tint;",
            &uniforms(&[("tint", 0.5)]),
            "toon",
        )
        .unwrap();
        let gen = generate_material_shader(base, &p).unwrap();
        assert!(gen.contains("patch_a: vec4<f32>"), "{gen}");
        assert!(gen.contains("let tint: f32 = material.patch_a.y;"), "{gen}");
        assert!(gen.contains("color = color * tint;"), "{gen}");
        // Fields land INSIDE the struct: the struct closes right after patch_c.
        assert!(gen.contains("    patch_c: vec4<f32>,\n}\n"), "{gen}");
        // Snippet lands before the return.
        assert!(gen.find("color = color * tint;").unwrap() < gen.rfind("return vec4<f32>(color, 1.0);").unwrap());
    }

    #[test]
    fn generated_post_shader_fills_template() {
        let p = validate_patch("post.color", "color = color * boost;", &uniforms(&[("boost", 2.0)]), "pbr")
            .unwrap();
        let gen = generate_post_shader(&p);
        assert!(gen.contains("let boost: f32 = uniforms.u0;"), "{gen}");
        assert!(gen.contains("color = color * boost;"), "{gen}");
        assert!(!gen.contains("__UNIFORM_LETS__") && !gen.contains("__SNIPPET__"), "{gen}");
        // The filled template is itself valid WGSL (no Bevy imports
        // beyond the two the engine resolves — naga cannot check the
        // imports, so this asserts the splice shape only).
        assert!(gen.contains("fn fragment_main"), "{gen}");
    }

    #[test]
    fn generated_file_name_is_deterministic() {
        let p1 = validate_patch("post.color", "color = color;", &[], "pbr").unwrap();
        let p2 = validate_patch("post.color", "color = color;", &[], "pbr").unwrap();
        assert_eq!(generated_file_name(&p1), generated_file_name(&p2));
        let p3 = validate_patch("post.color", "color = color * 2.0;", &[], "pbr").unwrap();
        assert_ne!(generated_file_name(&p1), generated_file_name(&p3));
    }
}
