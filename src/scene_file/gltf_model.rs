use super::*;

/// The error a `model = "..."` reference returns on the web build.
/// Same testability pattern as M1 (W6).
#[cfg(any(target_arch = "wasm32", test))]
pub(super) fn wasm_no_model_error(source: &str, path: &str) -> String {
    format!(
        "{source}: model {path:?} cannot be checked on the web build (no filesystem in a browser); .glb models are not supported in the browser preview yet — remove the model, or render this scene natively"
    )
}

/// Validate one `model = "..."` reference at parse time (glTF spike):
/// `.glb` only, file must exist under the asset root, JSON chunk must
/// parse, only the material extensions in
/// `gltf_spike::LOADED_MATERIAL_EXTENSIONS` (and none of their
/// feature-gated textures), OPAQUE materials only, and a named animation
/// clip must exist. `Err` is a hard scene-parse error naming the problem.
#[cfg(target_arch = "wasm32")]
pub(super) fn validate_gltf_model(
    path: &str,
    _animation: Option<&str>,
    source: &str,
) -> Result<GltfModelRef, String> {
    Err(wasm_no_model_error(source, path))
}

/// Native definition: body identical to the v1 tree.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn validate_gltf_model(
    path: &str,
    animation: Option<&str>,
    source: &str,
) -> Result<GltfModelRef, String> {
    if !path.ends_with(".glb") {
        return Err(format!(
            "{source}: model {path:?} must end in .glb (single-file binary glTF only in the spike)"
        ));
    }
    let full = asset_root().join("assets").join(path);
    if !full.is_file() {
        return Err(format!(
            "{source}: model {path:?} not found under the asset root ({}); copy the .glb into assets/ first — models are never downloaded at render time",
            full.display()
        ));
    }
    let info = inspect_gltf_file(&full).map_err(|e| format!("{source}: {e}"))?;
    check_model_extensions(&info, path, source)?;
    if !info.non_opaque_materials.is_empty() {
        return Err(format!(
            "{source}: model {path:?} has non-OPAQUE material(s) {} — only OPAQUE is in scope for the spike",
            info.non_opaque_materials.join(", ")
        ));
    }
    let clip_count = info.animation_names.len();
    let clip_index = match animation {
        Some(name) => match info
            .animation_names
            .iter()
            .position(|n| n.as_deref() == Some(name))
            .or_else(|| clip_index_form(name, clip_count))
        {
            Some(i) => i,
            None => {
                let avail: Vec<String> = info
                    .animation_names
                    .iter()
                    .map(|n| n.clone().unwrap_or_else(|| "(unnamed)".to_string()))
                    .collect();
                return Err(format!(
                    "{source}: model {path:?} has no animation clip {name:?}; clips: {} (a clip can also be named by its index, \"#0\" for the first)",
                    if avail.is_empty() {
                        "(none)".to_string()
                    } else {
                        avail.join(", ")
                    }
                ));
            }
        },
        // No clip named: default clip 0 (static models ignore it;
        // CesiumMan's single clip is unnamed, so it is clip 0).
        None => 0,
    };
    Ok(GltfModelRef {
        path: path.to_string(),
        clip_index,
        clip_count,
        extensions: info.extensions_used.clone(),
        has_transmission: info.has_transmission,
        has_clearcoat: info.has_clearcoat,
        has_anisotropy: info.has_anisotropy,
        has_emission: info.has_emission,
        primitives_without_tangents: info.primitives_without_tangents.clone(),
        rig: std::sync::Arc::new(info.rig.clone()),
        materials: std::sync::Arc::new(info.materials.clone()),
        uses_default_material: info.uses_default_material,
    })
}

/// WP-B2: the extension allow-list of [`validate_gltf_model`], on an
/// already inspected file (pure, so the tests can feed it a synthetic
/// file).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn check_model_extensions(
    info: &crate::gltf_spike::GltfFileInfo,
    path: &str,
    source: &str,
) -> Result<(), String> {
    // WP-B2: an allow-list instead of the blanket refusal. Only the
    // material extensions Bevy 0.20.1's loader really turns into
    // StandardMaterial fields with the engine's feature set pass, and
    // only when the file uses none of their texture fields that Bevy
    // reads under a cargo feature the engine leaves off (the texture
    // would be dropped silently). Everything else stays a hard error
    // naming the extension.
    let loaded = crate::gltf_spike::LOADED_MATERIAL_EXTENSIONS;
    let refused: Vec<&String> = info
        .extensions_used
        .iter()
        .filter(|e| !loaded.iter().any(|(name, _)| name == e))
        .collect();
    if !refused.is_empty() {
        return Err(format!(
            "{source}: model {path:?} uses glTF extension(s) {} that the engine does not load; supported: {} (Bevy 0.20.1 loader, see docs/models.md) — re-export the model without them",
            refused.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
            loaded.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ")
        ));
    }
    if !info.anisotropic_without_tangents.is_empty() {
        return Err(format!(
            "{source}: model {path:?} uses KHR_materials_anisotropy (anisotropyStrength > 0) on primitive(s) {} without tangents (no TANGENT attribute and no normal texture, so Bevy 0.20.1's loader generates none); anisotropic lighting needs tangents — re-export the model with tangents",
            info.anisotropic_without_tangents.join(", ")
        ));
    }
    for (ext, field, material) in &info.extension_textures {
        if let Some((_, gated)) = loaded.iter().find(|(name, _)| name == ext) {
            if let Some((_, feature)) = gated.iter().find(|(f, _)| f == field) {
                return Err(format!(
                    "{source}: model {path:?} material[{material}] uses {ext} {field}, which Bevy 0.20.1 loads only with its `{feature}` cargo feature; the engine builds without it, so the texture would be dropped silently — remove the texture from the model (the extension's scalar factors are fine)"
                ));
            }
        }
    }
    Ok(())
}

/// WP-E1: `"#<i>"` names clip `i` by index (for files whose clips have
/// no name, such as CesiumMan and RiggedSimple). A clip whose name is
/// literally `"#<i>"` wins (matched before this is called).
pub(super) fn clip_index_form(name: &str, clip_count: usize) -> Option<usize> {
    name.strip_prefix('#')
        .and_then(|i| i.parse::<usize>().ok())
        .filter(|i| *i < clip_count)
}
