//! The images and fonts of one document, decoded once.
//!
//! Both arrive as file bytes inside the `.kvk`, and both cost far more to open
//! than a frame may take. A player keeps what it opened, and hands every scene
//! the same bytes: the GPU renderer recognises them and does not upload or
//! rasterise them again.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError};

use super::vello_scene::decode_png;
use crate::format;

/// Bytes many scenes share. Cloning shares them, and so keeps their identity.
#[derive(Clone)]
pub struct SharedBytes {
    bytes: Arc<Vec<u8>>,
    /// The same bytes as the renderer knows them; its caches go by the blob's id.
    #[cfg(feature = "vello-render")]
    blob: vello::peniko::Blob<u8>,
}

impl SharedBytes {
    #[cfg(feature = "vello-render")]
    pub(crate) fn blob(&self) -> vello::peniko::Blob<u8> {
        self.blob.clone()
    }
}

impl From<Vec<u8>> for SharedBytes {
    fn from(bytes: Vec<u8>) -> Self {
        let bytes = Arc::new(bytes);
        Self {
            #[cfg(feature = "vello-render")]
            blob: vello::peniko::Blob::new(bytes.clone()),
            bytes,
        }
    }
}

impl Deref for SharedBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl PartialEq for SharedBytes {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.bytes, &other.bytes) || self.bytes == other.bytes
    }
}

impl std::fmt::Debug for SharedBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SharedBytes({} bytes)", self.bytes.len())
    }
}

/// A decoded image.
#[derive(Debug, Clone)]
pub(crate) struct Bitmap {
    /// Premultiplied-alpha RGBA8, row-major.
    pub rgba: SharedBytes,
    pub width: u32,
    pub height: u32,
}

/// A font face with what the shaper works out about it up front.
pub(crate) struct Face {
    pub data: SharedBytes,
    pub shaper: harfrust::ShaperData,
}

/// What a player has opened so far. Entries go by the place of their bytes in
/// the document, which is the same for every parse of the same file.
#[derive(Default)]
pub struct AssetCache {
    opened: Mutex<Opened>,
}

#[derive(Default)]
struct Opened {
    images: HashMap<usize, Option<Bitmap>>,
    faces: HashMap<usize, Option<Arc<Face>>>,
}

impl std::fmt::Debug for AssetCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AssetCache")
    }
}

impl AssetCache {
    /// The image `png` holds, or `None` when it cannot be decoded.
    pub(crate) fn image(&self, document: &format::Document<'_>, png: &[u8]) -> Option<Bitmap> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        let at = offset(document, png);
        if let Some(known) = opened.images.get(&at) {
            return known.clone();
        }
        // The exporter writes an image once per node that shows it.
        let file = document._tab.buf();
        let twin = opened.images.iter().find_map(|(other, bitmap)| {
            (file.get(*other..*other + png.len()) == Some(png)).then(|| bitmap.clone())
        });
        let bitmap = twin.unwrap_or_else(|| {
            decode_png(png).map(|(rgba, width, height)| Bitmap {
                rgba: rgba.into(),
                width,
                height,
            })
        });
        opened.images.insert(at, bitmap.clone());
        bitmap
    }

    /// The face `data` holds, or `None` when it is not a font.
    pub(crate) fn face(&self, document: &format::Document<'_>, data: &[u8]) -> Option<Arc<Face>> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        opened
            .faces
            .entry(offset(document, data))
            .or_insert_with(|| {
                let font = skrifa::FontRef::new(data).ok()?;
                Some(Arc::new(Face {
                    shaper: harfrust::ShaperData::new(&font),
                    data: data.to_vec().into(),
                }))
            })
            .clone()
    }
}

/// Where `part`, a slice of the document, starts in it.
fn offset(document: &format::Document<'_>, part: &[u8]) -> usize {
    (part.as_ptr() as usize).wrapping_sub(document._tab.buf().as_ptr() as usize)
}
