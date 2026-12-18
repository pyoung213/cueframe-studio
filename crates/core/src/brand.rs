//! Brand styles: a project's look beyond its edit — caption treatment and font, the canvas
//! colour behind pictures, and how camera moves ease — saved by name to reuse on other projects.
use crate::camera::Motion;
use crate::{EditError, Project, captions, invalid};
use serde::{Deserialize, Serialize};

/// The look a project carries besides its caption style. Schema 20 added it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brand {
    /// Caption font family; the bundled font is used where it is not installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// The canvas colour where no picture covers it.
    pub background: [u8; 3],
    /// How new camera moves ease.
    pub motion: Motion,
}

impl Default for Brand {
    fn default() -> Self {
        Self {
            font: None,
            background: [0, 0, 0],
            motion: Motion::Smooth,
        }
    }
}

impl Brand {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A named, reusable look, saved outside any project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrandStyle {
    pub name: String,
    #[serde(default)]
    pub captions: captions::Style,
    #[serde(default)]
    pub brand: Brand,
}

impl BrandStyle {
    pub fn validate(&self) -> Result<(), EditError> {
        if self.name.trim().is_empty() || self.name.chars().count() > 60 {
            return invalid("Name the style in up to 60 characters.");
        }
        if self
            .brand
            .font
            .as_ref()
            .is_some_and(|f| f.trim().is_empty() || f.chars().count() > 100)
        {
            return invalid("A font is named in up to 100 characters.");
        }
        Ok(())
    }
}

impl Project {
    /// This project's look as a style named `name`.
    pub fn brand_style(&self, name: &str) -> BrandStyle {
        BrandStyle {
            name: name.trim().to_owned(),
            captions: self.caption_style,
            brand: self.brand.clone(),
        }
    }

    pub(crate) fn apply_brand(&mut self, style: &BrandStyle) -> Result<(), EditError> {
        style.validate()?;
        self.caption_style = style.captions;
        self.brand = style.brand.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use crate::captions::{Position, Preset, Style};

    #[test]
    fn a_saved_style_carries_to_another_project_in_one_step_and_back() {
        let mut source = Project::new("Launch video");
        source.caption_style = Style {
            burn_in: true,
            preset: Preset::Boxed,
            position: Position::Top,
        };
        source.brand = Brand {
            font: Some("Avenir Next".into()),
            background: [16, 24, 32],
            motion: Motion::Glide,
        };
        let style = source.brand_style("Acme");
        // Saved and read back exactly, missing fields default.
        let json = serde_json::to_string(&style).unwrap();
        assert_eq!(serde_json::from_str::<BrandStyle>(&json).unwrap(), style);
        let minimal: BrandStyle = serde_json::from_str(r#"{"name":"Bare"}"#).unwrap();
        assert!(minimal.brand.is_default());

        let mut other = Project::new("Tutorial");
        let before = other.clone();
        other
            .apply(Command::ApplyBrand {
                style: style.clone(),
            })
            .unwrap();
        assert_eq!(other.brand_style("Acme"), style);
        assert_eq!(other.tracks, before.tracks, "only the look changes");
        // New camera moves ease the brand's way.
        let (track, asset) = (other.tracks[0].id, uuid::Uuid::new_v4());
        other
            .add_asset(crate::Asset {
                id: asset,
                name: "Screen".into(),
                kind: crate::AssetKind::Image,
                file: "s.png".into(),
                duration_us: None,
                sound: None,
            })
            .unwrap();
        let clip = other
            .insert_clip(
                track,
                crate::Media::Video,
                crate::Clip::new(asset, 0, 0, 2_000_000),
            )
            .unwrap();
        other
            .apply(Command::CameraFocus {
                track,
                clip,
                focus: crate::camera::Focus {
                    x: 0.2,
                    y: 0.2,
                    width: 0.5,
                    height: 0.5,
                },
                zoom: 1.5,
                dim: 0.0,
                start_us: 0,
                end_us: 2_000_000,
            })
            .unwrap();
        assert_eq!(other.tracks[0].clips[0].camera[0].motion, Motion::Glide);
        let reopened = Project::from_json(&other.to_json().unwrap()).unwrap();
        assert_eq!(reopened.brand, style.brand);
        let bad = BrandStyle {
            name: " ".into(),
            ..style
        };
        assert!(other.apply(Command::ApplyBrand { style: bad }).is_err());
    }
}
