//! Recipes: how a value of an object was made, when that was by a `roll`, a
//! `pick` or a rolled variable. The value itself is where it always is; the
//! mirror keeps the text beside it, for `state`.

use std::sync::Arc;

use super::named_ids::AnyId;
use super::reprs::{EngineState, PacketId};
use super::vis::VisId;

/// Whose value it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RecipeOf {
    Object(AnyId),
    Packet(PacketId),
    Vis(VisId),
}

/// Which value of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RecipePart {
    Setting(&'static str),
    In,
    On,
    Clock,
    Steps,
    /// The notes of a receiver of the pipe, and its settings.
    Notes(usize),
    Receiver(usize, &'static str),
}

/// The value it gave, and how it was made: `0.24`, `roll(0.1, 0.3)`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Recipe {
    pub(crate) value: String,
    pub(crate) text: String,
    /// A `reroll` drew the value.
    pub(crate) again: bool,
}

/// Every recipe of the session. The mirror is copied often, this seldom
/// changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Recipes(Arc<Vec<(RecipeOf, RecipePart, Recipe)>>);

impl Recipes {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, (RecipeOf, RecipePart, Recipe)> {
        self.0.iter()
    }

    pub(crate) fn of(&self, id: RecipeOf) -> impl Iterator<Item = (RecipePart, &Recipe)> {
        (self.0.iter())
            .filter(move |r| r.0 == id)
            .map(|(_, part, recipe)| (*part, recipe))
    }

    pub(crate) fn get(&self, id: RecipeOf, part: RecipePart) -> Option<&Recipe> {
        self.of(id).find(|(p, _)| *p == part).map(|(_, r)| r)
    }

    /// `None` ends the recipe.
    pub(crate) fn set(&mut self, id: RecipeOf, part: RecipePart, recipe: Option<Recipe>) {
        if self.get(id, part) == recipe.as_ref() {
            return;
        }
        let list = Arc::make_mut(&mut self.0);
        list.retain(|r| r.0 != id || r.1 != part);
        list.extend(recipe.map(|r| (id, part, r)));
    }

    /// Forgets an object, whose ID another may get.
    pub(crate) fn forget(&mut self, id: RecipeOf) {
        if self.of(id).next().is_some() {
            Arc::make_mut(&mut self.0).retain(|r| r.0 != id);
        }
    }
}

/// A recipe that a waiting statement makes or ends.
pub(crate) type RecipeEdit = (RecipeOf, RecipePart, Option<Recipe>);

impl EngineState {
    /// What differs from the recipes of `old`.
    pub(super) fn recipe_edits(&self, old: &EngineState) -> Vec<RecipeEdit> {
        let gone = (old.recipes.0.iter())
            .filter(|(id, part, _)| self.recipes.get(*id, *part).is_none())
            .map(|(id, part, _)| (*id, *part, None));
        let new = (self.recipes.0.iter())
            .filter(|(id, part, r)| old.recipes.get(*id, *part) != Some(r))
            .map(|(id, part, r)| (*id, *part, Some(r.clone())));
        gone.chain(new).collect()
    }
}
