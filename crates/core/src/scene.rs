//! Scenes: named, non-overlapping time ranges laid over the one timeline. A scene marks story
//! structure only; adding, resizing or removing one never touches clips or media.
use crate::{EditError, MAX_PROJECT_US, MIN_CLIP_US, Micros, Project, invalid};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_SCENES: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub id: Uuid,
    pub name: String,
    /// First microsecond inside the scene.
    pub start_us: Micros,
    /// First microsecond after the scene. A position on a boundary belongs to the later scene.
    pub end_us: Micros,
    /// How the scene is entered; a cut when absent (schema 18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<crate::transition::Transition>,
}

impl Scene {
    pub fn contains(&self, at_us: Micros) -> bool {
        (self.start_us..self.end_us).contains(&at_us)
    }

    fn validate(&self) -> Result<(), EditError> {
        if self.name.trim().is_empty() || self.name.chars().count() > 100 {
            return invalid("A scene needs a name of up to 100 characters.");
        }
        if self.end_us < self.start_us.saturating_add(MIN_CLIP_US) || self.end_us > MAX_PROJECT_US {
            return invalid("A scene must last at least 10 ms and end within four hours.");
        }
        Ok(())
    }
}

impl Project {
    pub fn scene(&self, id: Uuid) -> Result<&Scene, EditError> {
        self.scenes
            .iter()
            .find(|s| s.id == id)
            .ok_or(EditError::SceneNotFound(id))
    }

    /// The scene at a timeline position. At a shared boundary this is the scene that starts there.
    pub fn scene_at(&self, at_us: Micros) -> Option<&Scene> {
        self.scenes.iter().find(|s| s.contains(at_us))
    }

    fn scene_index(&self, id: Uuid) -> Result<usize, EditError> {
        self.scenes
            .iter()
            .position(|s| s.id == id)
            .ok_or(EditError::SceneNotFound(id))
    }

    /// Puts a scene in start order, refusing overlap with any other scene.
    pub(crate) fn place_scene(&mut self, scene: Scene) -> Result<(), EditError> {
        scene.validate()?;
        if self.scenes.len() >= MAX_SCENES {
            return invalid("A project holds up to 500 scenes.");
        }
        let index = self.scenes.partition_point(|s| s.start_us < scene.start_us);
        let hits_previous = index > 0 && self.scenes[index - 1].end_us > scene.start_us;
        let hits_next = self
            .scenes
            .get(index)
            .is_some_and(|next| scene.end_us > next.start_us);
        if hits_previous || hits_next {
            return invalid("Scenes cannot overlap.");
        }
        self.scenes.insert(index, scene);
        Ok(())
    }

    pub(crate) fn add_scene(
        &mut self,
        name: String,
        start_us: Micros,
        end_us: Micros,
    ) -> Result<Uuid, EditError> {
        let id = Uuid::new_v4();
        self.place_scene(Scene {
            id,
            name,
            start_us,
            end_us,
            transition: None,
        })?;
        Ok(id)
    }

    pub(crate) fn rename_scene(&mut self, id: Uuid, name: String) -> Result<(), EditError> {
        let index = self.scene_index(id)?;
        let mut renamed = self.scenes[index].clone();
        renamed.name = name;
        renamed.validate()?;
        self.scenes[index] = renamed;
        Ok(())
    }

    pub(crate) fn resize_scene(
        &mut self,
        id: Uuid,
        start_us: Micros,
        end_us: Micros,
    ) -> Result<(), EditError> {
        let index = self.scene_index(id)?;
        let original = self.scenes.remove(index);
        let resized = Scene {
            start_us,
            end_us,
            ..original.clone()
        };
        self.place_scene(resized)
            .inspect_err(|_| self.scenes.insert(index, original))
    }

    /// Cuts a scene in two at a position at least 10 ms inside it. Returns the later half's ID.
    pub(crate) fn split_scene(&mut self, id: Uuid, at_us: Micros) -> Result<Uuid, EditError> {
        let index = self.scene_index(id)?;
        let scene = &self.scenes[index];
        if at_us < scene.start_us + MIN_CLIP_US || at_us + MIN_CLIP_US > scene.end_us {
            return invalid("Split at least 10 ms inside the scene.");
        }
        let later = Scene {
            id: Uuid::new_v4(),
            name: scene.name.clone(),
            start_us: at_us,
            end_us: scene.end_us,
            transition: None,
        };
        let created = later.id;
        self.scenes[index].end_us = at_us;
        self.scenes.insert(index + 1, later);
        Ok(created)
    }

    pub(crate) fn remove_scene(&mut self, id: Uuid) -> Result<(), EditError> {
        let index = self.scene_index(id)?;
        self.scenes.remove(index);
        Ok(())
    }

    pub(crate) fn validate_scenes(&self) -> Result<(), EditError> {
        if self.scenes.len() > MAX_SCENES {
            return invalid("A project holds up to 500 scenes.");
        }
        for scene in &self.scenes {
            scene.validate()?;
        }
        if self
            .scenes
            .windows(2)
            .any(|pair| pair[0].end_us > pair[1].start_us)
        {
            return invalid("Scenes must be in order and cannot overlap.");
        }
        Ok(())
    }
}
