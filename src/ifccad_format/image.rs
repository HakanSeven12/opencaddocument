//! Raster images. The picture's file is an external source of the drawing;
//! what CAD keeps about the file besides its path travels as its own record.

use super::*;
use acadrust::entities::{ClipBoundary, ClipMode, ClipType, ImageDisplayFlags, RasterImage};
use acadrust::objects::{ImageDefinition, ObjectType};
use ifccad::{IfccadClipOutline, IfccadExternalSourceContent, IfccadImage, IfccadImageClip};

/// The image as IFCCAD describes it, or nothing when that would change it.
pub(super) fn image_out(writer: &mut Writer, image: &RasterImage) -> Option<IfccadEntityKind> {
    let definition = image
        .definition_handle
        .and_then(|handle| writer.document.objects.get(&handle));
    let path = match definition {
        Some(ObjectType::ImageDefinition(definition)) => definition.file_name.clone(),
        _ => image.file_path.clone(),
    };
    let whole = ClipBoundary::full_image(image.size.x, image.size.y);
    let clip = match &image.clip_boundary {
        boundary if *boundary == whole && !image.clipping_enabled => None,
        boundary => Some(IfccadImageClip {
            outline: outline_out(boundary)?,
            inverted: boundary.clip_mode == ClipMode::Inside,
            enabled: image.clipping_enabled,
        }),
    };
    let clip_is_used = image
        .flags
        .contains(ImageDisplayFlags::USE_CLIPPING_BOUNDARY);
    let placed = [image.insertion_point, image.u_vector, image.v_vector]
        .into_iter()
        .flat_map(array)
        .chain([image.size.x, image.size.y])
        .all(f64::is_finite);
    if !placed
        || image.size.x < 0.0
        || image.size.y < 0.0
        || image.brightness.max(image.contrast).max(image.fade) > 100
        || (clip.is_some() && !clip_is_used)
    {
        return None;
    }
    let source_id = file_sources::register(
        writer,
        file_sources::Key::image(&path),
        &path,
        IfccadExternalSourceContent::Image {},
    )
    .ok()?;
    Some(IfccadEntityKind::Image(Box::new(IfccadImage {
        source_id,
        origin: array(image.insertion_point),
        pixel_x: array(image.u_vector),
        pixel_y: array(image.v_vector),
        size: [image.size.x, image.size.y],
        clip,
        brightness: image.brightness,
        contrast: image.contrast,
        fade: image.fade,
        shown: image.flags.contains(ImageDisplayFlags::SHOW_IMAGE),
        shown_unaligned: image.flags.contains(ImageDisplayFlags::SHOW_NOT_ALIGNED),
        transparent: image.flags.contains(ImageDisplayFlags::TRANSPARENCY_ON),
    })))
}

fn outline_out(boundary: &ClipBoundary) -> Option<IfccadClipOutline> {
    let mut vertices = boundary.vertices.iter().map(|v| [v.x, v.y]);
    let outline = match boundary.clip_type {
        ClipType::Rectangular => IfccadClipOutline::Rectangle {
            corners: [vertices.next()?, vertices.next()?],
        },
        ClipType::Polygonal => IfccadClipOutline::Polygon {
            vertices: vertices.collect(),
        },
    };
    outline.validate().ok()?;
    Some(outline)
}

pub(super) fn image_in(source: &IfccadImage, names: &Names) -> Result<EntityType, Error> {
    let file = names
        .file_sources
        .iter()
        .find(|file| file.id == source.source_id)
        .ok_or("missing image source")?;
    let [width, height] = source.size;
    let path = file_sources::cad_path(file)?;
    let mut image = RasterImage::new(&path, vector(source.origin), width, height);
    image.u_vector = vector(source.pixel_x);
    image.v_vector = vector(source.pixel_y);
    image.brightness = source.brightness;
    image.contrast = source.contrast;
    image.fade = source.fade;
    image.flags = ImageDisplayFlags::USE_CLIPPING_BOUNDARY;
    image.flags.set(ImageDisplayFlags::SHOW_IMAGE, source.shown);
    image
        .flags
        .set(ImageDisplayFlags::SHOW_NOT_ALIGNED, source.shown_unaligned);
    image
        .flags
        .set(ImageDisplayFlags::TRANSPARENCY_ON, source.transparent);
    if let Some(clip) = &source.clip {
        let point = |[x, y]: [f64; 2]| Vector2::new(x, y);
        image.clip_boundary = match &clip.outline {
            IfccadClipOutline::Rectangle { corners: [a, b] } => {
                ClipBoundary::rectangular(point(*a), point(*b))
            }
            IfccadClipOutline::Polygon { vertices } => {
                ClipBoundary::polygonal(vertices.iter().copied().map(point).collect())
            }
        };
        if clip.inverted {
            image.clip_boundary.clip_mode = ClipMode::Inside;
        }
        image.clipping_enabled = clip.enabled;
    }
    Ok(EntityType::RasterImage(image))
}

/// Tie every image to the definition of its file and to its reactor.
pub(super) fn link_definitions(document: &mut Document) {
    let images: Vec<(Handle, String, (u32, u32))> = document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::RasterImage(image) if image.definition_handle.is_none() => Some((
                image.common.handle,
                image.file_path.clone(),
                (image.size.x as u32, image.size.y as u32),
            )),
            _ => None,
        })
        .collect();
    if images.is_empty() {
        return;
    }
    let mut definitions = BTreeMap::new();
    let mut reactors = HashMap::new();
    for (handle, object) in &document.objects {
        match object {
            ObjectType::ImageDefinition(definition) => {
                let known = definitions
                    .entry(definition.file_name.clone())
                    .or_insert(*handle);
                *known = (*known).min(*handle);
            }
            ObjectType::ImageDefinitionReactor(reactor) => {
                reactors.insert(reactor.image_handle, *handle);
            }
            _ => {}
        }
    }
    for (image, path, size) in images {
        let definition = *definitions
            .entry(path)
            .or_insert_with_key(|path| new_definition(document, path, size));
        if let Some(EntityType::RasterImage(entity)) = document.get_entity_mut(image) {
            entity.definition_handle = Some(definition);
            entity.definition_reactor_handle = reactors.get(&image).copied();
        }
    }
}

fn new_definition(document: &mut Document, path: &str, (width, height): (u32, u32)) -> Handle {
    let owner = document.ensure_subdictionary("ACAD_IMAGE_DICT");
    let handle = document.allocate_handle();
    let mut definition = ImageDefinition::with_dimensions(path, width, height);
    definition.handle = handle;
    definition.owner = owner;
    definition.is_loaded = true;
    document
        .objects
        .insert(handle, ObjectType::ImageDefinition(definition));
    if let Some(ObjectType::Dictionary(dictionary)) = document.objects.get_mut(&owner) {
        let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let name = match dictionary.get(file) {
            None => file.to_owned(),
            Some(_) => format!("{file} {:X}", handle.value()),
        };
        dictionary.insert(name, handle);
    }
    handle
}
