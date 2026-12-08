//! R4 (review of v2.16.1): the one definition of «the same material» — the
//! effective set the renderer draws with: every factor, alpha mode, which
//! texture each slot uses and the UV set it reads. Two glTF materials with
//! different indices but the same set are the same here; a primitive with no
//! material has the glTF default set, which counts like any other.
use crate::{DrawRange, MeshPrimitive, Texture, UvBindings};
use std::sync::Arc;

/// Comparable while the textures it names are alive (textures compare by
/// identity: the same decoded image, not equal pixels).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MaterialKey {
    base_color: [u32; 4],
    metallic_roughness: [u32; 2],
    emissive_factor: [u32; 3],
    normal_scale: u32,
    occlusion_strength: u32,
    alpha_cutoff: Option<u32>,
    blend: bool,
    /// Color, metallic-roughness, normal, occlusion, emissive.
    textures: [usize; 5],
    uv_bindings: UvBindings,
}

fn texture(t: &Option<Arc<Texture>>) -> usize {
    t.as_ref().map_or(0, |t| Arc::as_ptr(t) as usize)
}

impl MaterialKey {
    pub fn of_draw(d: &DrawRange) -> Self {
        Self {
            base_color: d.base_color.map(f32::to_bits),
            metallic_roughness: d.metallic_roughness.map(f32::to_bits),
            emissive_factor: d.emissive_factor.map(f32::to_bits),
            normal_scale: d.normal_scale.to_bits(),
            occlusion_strength: d.occlusion_strength.to_bits(),
            alpha_cutoff: d.alpha_cutoff.map(f32::to_bits),
            blend: d.blend,
            textures: [
                texture(&d.color_texture),
                texture(&d.metallic_roughness_texture),
                texture(&d.normal_texture),
                texture(&d.occlusion_texture),
                texture(&d.emissive_texture),
            ],
            uv_bindings: d.uv_bindings,
        }
    }
    pub fn of_primitive(m: &MeshPrimitive) -> Self {
        Self {
            base_color: m.base_color.map(f32::to_bits),
            metallic_roughness: m.metallic_roughness.map(f32::to_bits),
            emissive_factor: m.emissive_factor.map(f32::to_bits),
            normal_scale: m.normal_scale.to_bits(),
            occlusion_strength: m.occlusion_strength.to_bits(),
            alpha_cutoff: m.alpha_cutoff.map(f32::to_bits),
            blend: m.blend,
            textures: [
                texture(&m.color_texture),
                texture(&m.metallic_roughness_texture),
                texture(&m.normal_texture),
                texture(&m.occlusion_texture),
                texture(&m.emissive_texture),
            ],
            uv_bindings: m.uv_bindings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TextureImage, TextureSampler};

    fn shared_texture() -> Arc<Texture> {
        Arc::new(Texture {
            image: Arc::new(TextureImage {
                width: 2,
                height: 2,
                rgba: Arc::from([128; 16]),
            }),
            sampler: TextureSampler::default(),
        })
    }
    fn primitive(texture: &Arc<Texture>) -> MeshPrimitive {
        let mut m = crate::tests::parts().meshes.remove(0);
        m.normal_texture = Some(texture.clone());
        m.occlusion_texture = Some(texture.clone());
        m
    }

    #[test]
    fn shared_images_with_other_strengths_are_other_materials() {
        let texture = shared_texture();
        let a = primitive(&texture);
        let mut b = primitive(&texture);
        b.normal_scale = 0.5;
        let mut c = primitive(&texture);
        c.occlusion_strength = 0.25;
        let key = MaterialKey::of_primitive;
        assert_ne!(key(&a), key(&b));
        assert_ne!(key(&a), key(&c));
        let mut d = primitive(&texture);
        d.uv_bindings.normal = Some(1);
        assert_ne!(key(&a), key(&d));
    }

    #[test]
    fn identical_materials_are_one_and_default_is_one() {
        let texture = shared_texture();
        // Two glTF materials with the same set (different indices in the
        // file) are one material here.
        let key = MaterialKey::of_primitive;
        assert_eq!(key(&primitive(&texture)), key(&primitive(&texture)));
        // The same image under another texture object is another texture.
        assert_ne!(
            key(&primitive(&texture)),
            key(&primitive(&shared_texture()))
        );
        let default = crate::tests::parts().meshes.remove(0);
        assert_eq!(key(&default), key(&crate::tests::parts().meshes.remove(0)));
    }
}
