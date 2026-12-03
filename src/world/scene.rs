//! Operations on scene objects receive the accumulated local-to-query frame.
use anyhow::Result;
use wgame::shapes::Polygon;

use super::{Global, InfinitePlane, Object, horosphere::PreparedHorosphere};
use crate::pose::Pose;

pub(crate) trait SceneObject {
    fn visit(&self, parent: Pose, visitor: &mut dyn SceneVisitor) -> Result<()>;
}

pub(crate) trait SceneVisitor {
    /// Bounds enclose all interactive geometry in this group.
    fn enter_group(&mut self, _frame: Pose, _interaction_radius: f64) -> bool {
        true
    }
    fn meshes(&mut self, _frame: Pose, _objects: &[Object<Polygon>]) -> Result<()> {
        Ok(())
    }
    fn planes(&mut self, _frame: Pose, _objects: &[Object<InfinitePlane>]) -> Result<()> {
        Ok(())
    }
    fn shell(&mut self, _frame: Pose, _shell: &PreparedHorosphere) -> Result<()> {
        Ok(())
    }
    fn trunks(&mut self, _frame: Pose, _trunks: &[Trunk]) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Group<T> {
    pub pose: Pose,
    pub interaction_radius: f64,
    pub children: T,
}

impl<T: SceneObject> SceneObject for Group<T> {
    fn visit(&self, parent: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        let frame = parent.chain(&self.pose)?;
        if visitor.enter_group(frame, self.interaction_radius) {
            self.children.visit(frame, visitor)?;
        }
        Ok(())
    }
}

impl<T: SceneObject> SceneObject for Vec<T> {
    fn visit(&self, parent: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        for child in self {
            child.visit(parent, visitor)?;
        }
        Ok(())
    }
}

impl SceneObject for Box<dyn SceneObject> {
    fn visit(&self, parent: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        (**self).visit(parent, visitor)
    }
}

impl SceneObject for Object<Polygon> {
    fn visit(&self, parent: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        visitor.meshes(parent, std::slice::from_ref(self))
    }
}

impl SceneObject for Object<InfinitePlane> {
    fn visit(&self, parent: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        visitor.planes(parent, std::slice::from_ref(self))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Capsule {
    pub height: f64,
    pub radius: f64,
}

impl Capsule {
    pub fn scaled(self, size: f64) -> Self {
        Self {
            height: self.height * size,
            radius: self.radius * size,
        }
    }
}

/// A tree's upright capsule, in its tile's coordinate frame.
#[derive(Clone, Copy)]
pub(crate) struct Trunk {
    pub root: [f64; 4],
    pub shape: Capsule,
}

impl SceneObject for Trunk {
    fn visit(&self, parent: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        visitor.trunks(parent, std::slice::from_ref(self))
    }
}

impl SceneObject for PreparedHorosphere {
    fn visit(&self, frame: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        visitor.shell(frame, self)
    }
}

impl SceneObject for Global {
    fn visit(&self, frame: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        self.earth.visit(frame, visitor)?;
        for sun in &self.suns {
            sun.disk().visit(frame, visitor)?;
        }
        self.objects.visit(frame, visitor)?;
        self.horospheres.visit(frame, visitor)
    }
}
