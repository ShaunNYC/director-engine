//! Canonical GPU preparation order for the engine's own material types.
//!
//! Why this exists (WP8 item 1, "build-identity pixel"): Bevy 0.20
//! collects the material assets to upload each frame in a `HashSet`
//! (`bevy_render::erased_render_asset::extract_erased_render_asset`,
//! `needs_extracting.drain()`), and `AssetId<A>`'s `Hash` mixes in
//! `TypeId::of::<A>()` (`bevy_asset` `id.rs`). For a material type
//! defined in THIS crate (`ToonMaterial`, `FlatMaterial`,
//! `AuxMaterial`) the `TypeId` is derived from this crate's build
//! metadata, which cargo changes whenever a direct dependency is added
//! or removed. So the upload order, hence the material bind-group
//! index each material is given (`MaterialBindGroupNonBindlessAllocator`
//! hands out indices in call order), hence the sort order of the
//! opaque batch sets (`Opaque3dBatchSetKey::material_bind_group_index`)
//! changed with the dependency list. Draw order is invisible except
//! where two surfaces have exactly equal depth; there the later draw
//! wins (`GreaterEqual` depth test), and one MSAA sample flipped.
//!
//! Fix: sort the frame's extracted material list by `AssetId` (the
//! main-world allocation index, which follows the deterministic spawn
//! order) right before Bevy prepares it. Nothing else changes: the
//! same assets are prepared in the same frame, only in a canonical
//! order, so bind-group indices follow creation order on every build.
//! This uses Bevy's own public `ExtractedAssets::extracted` Vec and
//! system ordering; no Bevy code is forked.

use bevy::pbr::{Material, MeshMaterial3d};
use bevy::prelude::*;
use bevy::render::erased_render_asset::{prepare_erased_assets, ExtractedAssets};
use bevy::render::{Render, RenderApp, RenderSystems};
use core::hash::Hash;
use core::marker::PhantomData;

/// Sort `M`'s extracted assets by id before `prepare_erased_assets`
/// runs. Add next to `MaterialPlugin::<M>` (any order).
pub struct CanonicalMaterialOrderPlugin<M>(PhantomData<M>);

impl<M> Default for CanonicalMaterialOrderPlugin<M> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<M: Material> Plugin for CanonicalMaterialOrderPlugin<M>
where
    M::Data: PartialEq + Eq + Hash + Clone,
{
    fn build(&self, app: &mut App) {
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app.add_systems(
                Render,
                sort_extracted_materials::<M>
                    .in_set(RenderSystems::PrepareAssets)
                    .before(prepare_erased_assets::<MeshMaterial3d<M>>),
            );
        }
    }
}

fn sort_extracted_materials<M: Material>(extracted: Option<ResMut<ExtractedAssets<MeshMaterial3d<M>>>>)
where
    M::Data: PartialEq + Eq + Hash + Clone,
{
    if let Some(mut extracted) = extracted {
        if extracted.extracted.len() > 1 {
            sort_by_asset_id(&mut extracted.extracted);
        }
    }
}

/// The canonical order: ascending `AssetId` (`AssetIndex` orders by generation, then index;
/// UUID ids after index ids). Stable, so equal ids (never produced by
/// Bevy within one frame) would keep their relative order.
pub(crate) fn sort_by_asset_id<A: Asset, T>(items: &mut [(AssetId<A>, T)]) {
    items.sort_by(|a, b| a.0.cmp(&b.0));
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::AssetIndex;

    #[derive(Asset, TypePath)]
    struct Dummy;

    fn id(index: u32) -> AssetId<Dummy> {
        AssetId::from(AssetIndex::from_bits(index as u64))
    }

    #[test]
    fn sorts_hash_order_into_creation_order() {
        let mut items = vec![(id(3), 'c'), (id(0), 'a'), (id(7), 'd'), (id(1), 'b')];
        sort_by_asset_id(&mut items);
        let order: Vec<char> = items.iter().map(|(_, c)| *c).collect();
        assert_eq!(order, vec!['a', 'b', 'c', 'd']);
    }
}
