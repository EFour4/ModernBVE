//! Whole-resource dependencies for a single ordered command stream.
//!
//! Each handle must identify one underlying allocation, including across views.
//! Passes run in insertion order so that clears, draws and copies keep their
//! original semantics. Transitions precede the command that needs them.

use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceState {
    ColorTarget,
    DepthWrite,
    /// Includes read-modify-write access through a storage binding.
    StorageWrite,
    ShaderRead,
    Indirect,
    Index,
    CopySrc,
    CopyDst,
}

impl ResourceState {
    fn writes(self) -> bool {
        matches!(
            self,
            Self::ColorTarget | Self::DepthWrite | Self::StorageWrite | Self::CopyDst
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Barrier<R> {
    pub resource: R,
    /// `None` marks first use in this graph. The backend supplies the actual
    /// initial state, preserving any contents from previous submissions.
    pub before: Option<ResourceState>,
    /// Equal states require ordering writes even without a layout change.
    pub after: ResourceState,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Pass<R, C> {
    pub command: C,
    pub barriers: Vec<Barrier<R>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum GraphError {
    #[error("one resource requires both {first:?} and {second:?} in the same pass")]
    ConflictingAccess {
        first: ResourceState,
        second: ResourceState,
    },
}

#[derive(Debug)]
pub struct RenderGraph<R, C> {
    states: BTreeMap<R, ResourceState>,
    passes: Vec<Pass<R, C>>,
}

impl<R, C> Default for RenderGraph<R, C> {
    fn default() -> Self {
        Self {
            states: BTreeMap::new(),
            passes: Vec::new(),
        }
    }
}

impl<R: Copy + Ord, C> RenderGraph<R, C> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Declare one state per resource. Duplicate declarations are coalesced.
    /// Reject incompatible roles before modifying the graph's state history.
    pub fn push(
        &mut self,
        command: C,
        accesses: impl IntoIterator<Item = (R, ResourceState)>,
    ) -> Result<(), GraphError> {
        let mut required = BTreeMap::new();
        for (resource, second) in accesses {
            if let Some(first) = required.insert(resource, second)
                && first != second
            {
                return Err(GraphError::ConflictingAccess { first, second });
            }
        }
        let mut barriers = Vec::new();
        for (resource, after) in required {
            let before = self.states.insert(resource, after);
            if before != Some(after) || after.writes() {
                barriers.push(Barrier {
                    resource,
                    before,
                    after,
                });
            }
        }
        self.passes.push(Pass { command, barriers });
        Ok(())
    }

    pub fn into_passes(self) -> impl Iterator<Item = Pass<R, C>> {
        self.passes.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::ResourceState::*;
    use super::*;

    #[test]
    fn depth_cascades_transition_independently_before_sampling() -> Result<(), GraphError> {
        // LibRender2/Shadows/CascadedShadowMap.cs writes one cascade at a
        // time, then binds the entire set for reading in the scene pass.
        let mut graph = RenderGraph::new();
        graph.push("near", [(0, DepthWrite)])?;
        graph.push("far", [(1, DepthWrite)])?;
        graph.push("scene", [(1, ShaderRead), (0, ShaderRead)])?;
        graph.push("alpha", [(0, ShaderRead), (1, ShaderRead)])?;
        let passes: Vec<_> = graph.into_passes().collect();
        assert_eq!(
            passes.iter().map(|p| p.command).collect::<Vec<_>>(),
            ["near", "far", "scene", "alpha"]
        );
        assert_eq!(
            passes[2].barriers,
            [0, 1].map(|resource| Barrier {
                resource,
                before: Some(DepthWrite),
                after: ShaderRead,
            })
        );
        assert!(passes[3].barriers.is_empty());
        Ok(())
    }

    #[test]
    fn storage_writes_order_before_reuse_draw_and_copy() -> Result<(), GraphError> {
        let mut graph = RenderGraph::new();
        for state in [StorageWrite, StorageWrite, Indirect, CopySrc, StorageWrite] {
            graph.push((), [(7, state), (7, state)])?;
        }
        let timeline = graph
            .into_passes()
            .flat_map(|p| p.barriers)
            .map(|b| (b.before, b.after))
            .collect::<Vec<_>>();
        assert_eq!(
            timeline,
            [
                (None, StorageWrite),
                (Some(StorageWrite), StorageWrite),
                (Some(StorageWrite), Indirect),
                (Some(Indirect), CopySrc),
                (Some(CopySrc), StorageWrite),
            ]
        );
        Ok(())
    }

    #[test]
    fn invalid_pass_leaves_previous_and_new_resources_untouched() -> Result<(), GraphError> {
        let mut graph = RenderGraph::new();
        graph.push((), [(0, ColorTarget)])?;
        assert_eq!(
            graph.push((), [(0, CopySrc), (1, CopyDst), (1, CopySrc)]),
            Err(GraphError::ConflictingAccess {
                first: CopyDst,
                second: CopySrc
            })
        );
        graph.push((), [(0, CopySrc), (1, CopyDst)])?;
        let passes: Vec<_> = graph.into_passes().collect();
        assert_eq!(passes.len(), 2);
        assert_eq!(passes[1].barriers[0].before, Some(ColorTarget));
        assert_eq!(passes[1].barriers[1].before, None);
        Ok(())
    }
}
