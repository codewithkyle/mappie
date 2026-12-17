//! The map's LUTs on the GPU, for the blit to look colours up in.

use mappie_doc::lut::Cube;
use mappie_doc::{ElementId, Lut};
use wgpu::util::DeviceExt;

pub(crate) struct Luts {
    loaded: Vec<(ElementId, Cube, wgpu::TextureView)>,
    /// Stands in where there's no LUT.
    pub none: wgpu::TextureView,
}

impl Luts {
    pub fn new(device: &wgpu::Device) -> Self {
        let none = device.create_texture(&descriptor("no LUT", 1));
        Self {
            loaded: Vec::new(),
            none: none.create_view(&Default::default()),
        }
    }

    pub fn get(&self, id: ElementId) -> Option<&wgpu::TextureView> {
        let found = self.loaded.iter().find(|(i, ..)| *i == id);
        found.map(|(_, _, view)| view)
    }

    pub fn clear(&mut self) {
        self.loaded.clear();
    }

    /// Holds `luts` and no others, loading those that aren't yet. Another
    /// map's can have the same ids, so it's what's in them that counts.
    pub fn fit(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, luts: &[Lut]) {
        let mut had = std::mem::take(&mut self.loaded);
        for lut in luts {
            let same = |(id, cube, _): &(_, Cube, _)| *id == lut.id && cube.is_same(&lut.cube);
            let held = match had.iter().position(same) {
                Some(i) => had.swap_remove(i),
                None => (lut.id, lut.cube.clone(), load(device, queue, &lut.cube)),
            };
            self.loaded.push(held);
        }
    }
}

fn descriptor(label: &str, side: u32) -> wgpu::TextureDescriptor<'_> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: side,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    }
}

fn load(device: &wgpu::Device, queue: &wgpu::Queue, cube: &Cube) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &descriptor("LUT", cube.side()),
            wgpu::util::TextureDataOrder::LayerMajor,
            &cube.rgba(),
        )
        .create_view(&Default::default())
}
