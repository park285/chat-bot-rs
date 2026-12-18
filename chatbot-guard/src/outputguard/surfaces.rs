use std::borrow::Cow;
use std::collections::HashSet;

use crate::guardtext::{self, Views};

use super::work::{self, Work};

const VIEWS_PER_TEXT: usize = 4;

pub(super) struct TextSurfaces {
    normalized: Option<String>,
    surfaces: Vec<String>,
}

impl TextSurfaces {
    pub(super) fn of(text: &str, protected: bool, work: &Work) -> Self {
        let forms = Forms::new(text, protected, work);
        let normalized = protected.then(|| forms.normalized_text(work));
        let mut surfaces = Vec::with_capacity(VIEWS_PER_TEXT + usize::from(protected));
        forms.push_into(&mut surfaces, work);
        Self {
            normalized,
            surfaces: compact(surfaces),
        }
    }

    pub(super) fn normalized(&self) -> Option<&str> {
        self.normalized.as_deref()
    }

    pub(super) fn surfaces(&self) -> &[String] {
        &self.surfaces
    }

    pub(super) fn with_candidates(
        self,
        candidates: &[String],
        protected: bool,
        work: &Work,
    ) -> Vec<String> {
        let mut surfaces = self.surfaces;
        for candidate in candidates {
            Forms::new(candidate, protected, work).push_into(&mut surfaces, work);
        }
        compact(surfaces)
    }
}

struct Forms<'t> {
    text: &'t str,
    protected: bool,
    stripped: Cow<'t, str>,
    views: Views,
    stripped_views: Option<Views>,
}

impl<'t> Forms<'t> {
    fn new(text: &'t str, protected: bool, work: &Work) -> Self {
        let views = views_of(text, work);
        let stripped = guardtext::strip_format_and_combining(text);
        let stripped_views = (stripped != text).then(|| views_of(&stripped, work));
        Self {
            text,
            protected,
            stripped,
            views,
            stripped_views,
        }
    }

    fn normalized_text(&self, work: &Work) -> String {
        if self.views.raw == self.text {
            self.views.norm.clone()
        } else {
            normalize(self.text, work)
        }
    }

    fn stripped_norm(&self, work: &Work) -> Option<String> {
        match &self.stripped_views {
            None if self.views.raw == self.text => None,
            Some(views) if views.raw == *self.stripped => Some(views.norm.clone()),
            _ => Some(normalize(&self.stripped, work)),
        }
    }

    fn push_into(self, surfaces: &mut Vec<String>, work: &Work) {
        let stripped_norm = self.stripped_norm(work);
        let projection = self.protected.then(|| {
            projection_from_views(self.stripped_views.as_ref().unwrap_or(&self.views), work)
        });
        let Views { raw, norm, joined } = self.views;
        surfaces.extend([raw, norm, joined]);
        surfaces.extend(stripped_norm);
        surfaces.extend(projection);
    }
}

pub(super) fn of(text: &str, protected: bool, work: &Work) -> Vec<String> {
    let mut surfaces = Vec::with_capacity(VIEWS_PER_TEXT + usize::from(protected));
    Forms::new(text, protected, work).push_into(&mut surfaces, work);
    compact(surfaces)
}

pub(super) fn of_each(values: &[String], protected: bool, work: &Work) -> Vec<String> {
    let mut surfaces = Vec::with_capacity((VIEWS_PER_TEXT + usize::from(protected)) * values.len());
    for value in values {
        Forms::new(value, protected, work).push_into(&mut surfaces, work);
    }
    compact(surfaces)
}

pub(super) fn exact_projection(text: &str) -> String {
    let stripped = guardtext::strip_format_and_combining(text);
    projection_from_views(
        &guardtext::normalize_views(&stripped),
        &Work::new(usize::MAX),
    )
}

fn views_of(text: &str, work: &Work) -> Views {
    work.spend(work::normalize_units(text));
    guardtext::normalize_views(text)
}

fn normalize(text: &str, work: &Work) -> String {
    work.spend(work::normalize_units(text));
    guardtext::normalize(text)
}

fn projection_from_views(views: &Views, work: &Work) -> String {
    let joined = guardtext::join_short_separators(&views.raw, views.raw.len());
    let normalized = if joined == views.raw {
        Cow::Borrowed(views.norm.as_str())
    } else {
        Cow::Owned(normalize(&joined, work))
    };
    guardtext::join_short_separators(&normalized, normalized.len())
}

fn compact(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::with_capacity(values.len());
    values
        .into_iter()
        .filter(|value| !value.trim().is_empty() && seen.insert(value.clone()))
        .collect()
}
