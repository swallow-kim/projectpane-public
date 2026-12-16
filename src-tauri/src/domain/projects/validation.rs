use super::*;
use std::collections::HashSet;

pub(super) fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}
fn invalid() -> ProjectContractError {
    ProjectContractError::InvalidDocument
}
fn version(value: u32, supported: u32) -> Result<(), ProjectContractError> {
    match value {
        0 => Err(invalid()),
        value if value > supported => Err(ProjectContractError::UnsupportedSchema),
        _ => Ok(()),
    }
}
impl Workspace {
    pub fn validate(&self) -> Result<(), ProjectContractError> {
        if !matches!(self.layout, 1..=4)
            || self.active_pane >= usize::from(self.layout)
            || !self.columns.is_finite()
            || !(20.0..=80.0).contains(&self.columns)
            || !self.rows.is_finite()
            || !(20.0..=80.0).contains(&self.rows)
        {
            return Err(invalid());
        }
        let mut panes = HashSet::new();
        let mut tabs = HashSet::new();
        for pane in &self.panes {
            if !token(&pane.id)
                || !panes.insert(&pane.id)
                || !token(&pane.active_tab_id)
                || pane.tabs.is_empty()
                || pane.tabs.len() > 32
                || !pane.tabs.iter().any(|tab| tab.id == pane.active_tab_id)
            {
                return Err(invalid());
            }
            for tab in &pane.tabs {
                if !token(&tab.id) || !tabs.insert(&tab.id) {
                    return Err(invalid());
                }
                tab.path.validate().map_err(|_| invalid())?;
                tab.view.validate().map_err(|_| invalid())?;
                let scroll = &tab.scroll;
                if scroll.index >= 100_000
                    || !scroll.intra_row_offset.is_finite()
                    || !(0.0..30.0).contains(&scroll.intra_row_offset)
                    || [&scroll.entry_id, &scroll.focus_id].into_iter().any(|id| {
                        id.as_ref().is_some_and(|id| {
                            id.is_empty() || id.encode_utf16().count() > 2048 || id.contains('\0')
                        })
                    })
                {
                    return Err(invalid());
                }
            }
        }
        let mut trees = HashSet::new();
        let mut places = HashSet::new();
        for tree in &self.trees {
            let place = match tree.placement {
                TreePlacement::Window {} => None,
                TreePlacement::Pane { pane } if pane < self.panes.len() => Some(pane),
                TreePlacement::Pane { .. } => return Err(invalid()),
            };
            if !token(&tree.id)
                || !trees.insert(&tree.id)
                || !places.insert(place)
                || !TREE_WIDTHS.contains(&tree.width)
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
}
impl Project {
    pub fn validate(&self) -> Result<(), ProjectContractError> {
        version(self.schema_version, SCHEMA_VERSION)?;
        // Match ECMAScript whitespace explicitly (Rust trim also strips U+0085).
        let blank = self.name.chars().all(|c| {
            matches!(c,
            '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
        });
        if !token(&self.id)
            || self.revision > MAX_SAFE_REVISION
            || blank
            || self.name.len() > 1024
            || self.name.encode_utf16().count() > 256
            || self.name.chars().any(|c| c <= '\u{1f}')
        {
            return Err(invalid());
        }
        normalize_absolute_path(&self.root_path).map_err(|_| invalid())?;
        if self
            .color
            .as_deref()
            .is_some_and(|color| !PROJECT_COLORS.contains(&color))
        {
            return Err(invalid());
        }
        self.preset.as_ref().map_or(Ok(()), Workspace::validate)
    }
}
impl Session {
    pub fn validate(&self) -> Result<(), ProjectContractError> {
        version(self.schema_version, SCHEMA_VERSION)?;
        if !token(&self.project_id)
            || self.revision > MAX_SAFE_REVISION
            || self.project_revision > MAX_SAFE_REVISION
        {
            return Err(invalid());
        }
        self.workspace.validate()
    }
}
impl Settings {
    pub fn validate(&self) -> Result<(), ProjectContractError> {
        // Settings stay at version 1.
        version(self.schema_version, 1)?;
        if self.last_project_id.as_ref().is_some_and(|id| !token(id)) {
            return Err(invalid());
        }
        Ok(())
    }
}
