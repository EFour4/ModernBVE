//! Disk assembly follows Plugins/Object.Animated/Plugin.Parser.cs. Keep the
//! authored declarations alongside resolved resources for diagnostics.
use super::*;
use crate::{ResolvedAssetPath, StaticMesh32, mesh::read_mesh_with_encoding, vfs::combine_file};

#[derive(Debug, Default)]
pub struct AnimatedCollection {
    pub objects: Vec<LoadedObject>,
    pub sounds: Vec<LoadedSound>,
    pub warnings: Vec<DiagnosticWarning>,
}

#[derive(Debug)]
pub struct LoadedObject {
    pub declaration: Box<ObjectBlock>,
    /// One entry per state, including empty and unavailable prototypes.
    pub states: Vec<Option<StaticMesh32>>,
    /// Resolved alongside states so includes with identical relative names
    /// in different directories never alias the same geometry.
    pub sources: Vec<Option<PathBuf>>,
}

#[derive(Debug)]
pub struct LoadedSound {
    pub declaration: Box<SoundBlock>,
    pub files: Vec<Option<ResolvedAssetPath>>,
    /// State-change sounds take ownership of the last object in load order.
    pub object: Option<LoadedObject>,
}

/// Expand includes in declaration order. Each file resolves references in its
/// own directory, using the same explicit encoding override as the parent.
pub fn load_animated(
    path: &Path,
    encoding: Option<TextEncoding>,
) -> Result<AnimatedCollection, FormatError> {
    load(path, encoding, &mut Vec::new())
}

fn animated(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("animated"))
}

fn load(
    path: &Path,
    encoding: Option<TextEncoding>,
    ancestors: &mut Vec<PathBuf>,
) -> Result<AnimatedCollection, FormatError> {
    let path = path.canonicalize().map_err(|e| FormatError::io(path, e))?;
    if ancestors.contains(&path) {
        return Err(FormatError::Invalid(format!(
            "animated include cycle at {}",
            path.display()
        )));
    }
    if ancestors.len() >= 32 {
        return Err(FormatError::Invalid(
            "animated include depth exceeds 32".into(),
        ));
    }
    let doc = read_animated(&path, encoding)?;
    let base = path
        .parent()
        .ok_or_else(|| FormatError::Invalid("missing asset directory".into()))?;
    ancestors.push(path.clone());
    let mut result = AnimatedCollection {
        warnings: doc.warnings,
        ..Default::default()
    };
    for (section, line) in doc.sections.into_iter().zip(doc.section_lines) {
        let warning = |message| DiagnosticWarning {
            path: path.clone(),
            line,
            column: 1,
            message,
        };
        let resolve = |name: &str| {
            let file = combine_file(base, name)?;
            if file.0.is_file() {
                Ok(file)
            } else {
                Err(FormatError::Path {
                    path: file.0,
                    message: "missing asset".into(),
                })
            }
        };
        match section {
            AnimatedSection::Include(include) => {
                for name in include.files {
                    let file = match resolve(&name) {
                        Ok(file) => file.0,
                        Err(e) => {
                            // Block.GetNextPath ends this include list on failure.
                            result
                                .warnings
                                .push(warning(format!("include {name}: {e}")));
                            break;
                        }
                    };
                    if animated(&file) {
                        let mut child = load(&file, encoding, ancestors)?;
                        for object in &mut child.objects {
                            object.declaration.position += include.position;
                        }
                        result.objects.extend(child.objects);
                        result.sounds.extend(child.sounds);
                        result.warnings.extend(child.warnings);
                    } else {
                        let mesh = read_mesh_with_encoding(&file, encoding)?;
                        result.objects.push(LoadedObject {
                            declaration: Box::new(ObjectBlock::new(
                                include.position,
                                vec![Some(name)],
                            )),
                            states: vec![Some(mesh)],
                            sources: vec![Some(file)],
                        });
                    }
                }
            }
            AnimatedSection::Object(declaration) => {
                let repeat = declaration.texture_repeat();
                let mut states = Vec::with_capacity(declaration.states.len());
                let mut sources = Vec::with_capacity(declaration.states.len());
                for slot in &declaration.states {
                    let mut source = None;
                    let mesh = slot.as_ref().and_then(|name| {
                        match resolve(name).and_then(|file| {
                            let mesh = read_mesh_with_encoding(&file.0, encoding)?;
                            source = Some(file.0);
                            Ok(mesh)
                        }) {
                            Ok(mut mesh) => {
                                for batch in &mut mesh.batches {
                                    if repeat == [true, true] {
                                        batch.material.wrap = Some(repeat);
                                    } else if let Some(wrap) = &mut batch.material.wrap {
                                        wrap[0] |= repeat[0];
                                        wrap[1] |= repeat[1];
                                    }
                                }
                                Some(mesh)
                            }
                            Err(e) => {
                                result.warnings.push(warning(format!("state {name}: {e}")));
                                None
                            }
                        }
                    });
                    states.push(mesh);
                    sources.push(source);
                }
                result.objects.push(LoadedObject {
                    declaration,
                    states,
                    sources,
                });
            }
            AnimatedSection::Sound(declaration)
            | AnimatedSection::StateChangeSound(declaration) => {
                let files: Vec<_> = declaration
                    .files
                    .iter()
                    .map(|slot| {
                        slot.as_ref().and_then(|name| match resolve(name) {
                            Ok(file) => Some(file),
                            Err(e) => {
                                result.warnings.push(warning(format!("sound {name}: {e}")));
                                None
                            }
                        })
                    })
                    .collect();
                if declaration.single_buffer && files.first().is_none_or(Option::is_none) {
                    continue;
                }
                let object = if declaration.object_section.is_some() {
                    Some(result.objects.pop().ok_or_else(|| {
                        FormatError::parse(
                            &path,
                            line,
                            1,
                            "no preceding object after include expansion",
                        )
                    })?)
                } else {
                    None
                };
                result.sounds.push(LoadedSound {
                    declaration,
                    files,
                    object,
                });
            }
        }
    }
    ancestors.pop();
    Ok(result)
}
