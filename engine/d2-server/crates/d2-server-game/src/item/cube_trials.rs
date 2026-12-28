//! What a recipe takes and makes, for the test commands. A set of ingredients passes the check of the recipe itself.

use super::*;
use crate::item::affix::{CTX_FORCE_NAMED_ROW, list_mut};

/// Items to try for one ingredient: classes of its type, and new rolls of one that must have a certain stat.
const CLASSES: usize = 300;
const ROLLS: usize = 60;
const CUBE_CODE: u32 = u32::from_le_bytes(*b"box ");

/// Many recipes work only on an item with a certain stat, such as a stocker with something in it.
fn give_wanted_stat(tables: &ItemTables, recipe: &Recipe, item: &mut Item) {
    let Some((read, cmp)) = stat_op(recipe.op, 0xF) else { return };
    let Some(Some(wanted)) = threshold(tables, recipe.param, recipe.value) else { return };
    let id = recipe.param as u32;
    let now = item_stat(item, read, id);
    if stat_passes(cmp, now, wanted) {
        return;
    }
    // Only "not this value" is passed by another one.
    let missing = wanted.wrapping_sub(now).wrapping_add(i32::from(cmp == 2));
    match read {
        StatRead::Base => item.set(id, now.wrapping_add(missing)),
        StatRead::Current | StatRead::Bonus => {
            let list = list_mut(item, 0, 0x40);
            list.set(id, 0, list.get(id, 0).wrapping_add(missing));
        }
    }
}

impl Loot {
    fn recipe(&self, index: usize) -> Result<Recipe, String> {
        let recipes = &self.data.cube_recipes;
        recipes.get(index).cloned().ok_or_else(|| format!("the recipes are 0 to {}", recipes.len().saturating_sub(1)))
    }

    /// New items that together make the recipe work.
    pub(crate) fn recipe_ingredients(&mut self, player: &CubePlayer, index: usize) -> Result<Vec<Item>, String> {
        let recipe = self.recipe(index)?;
        let mut items = Vec::new();
        for (slot, input) in recipe.inputs.iter().enumerate() {
            if input.flags & (input_flag::ITEM | input_flag::TYPE) == 0 {
                continue;
            }
            for _ in 0..input.quantity.max(1) {
                let made = self.ingredient(player, &recipe, slot).ok_or_else(|| format!("no item was found for ingredient {}", slot + 1))?;
                items.push(made);
            }
        }
        let data = Arc::clone(&self.data);
        let all: Vec<usize> = (0..items.len()).collect();
        let fits = !items.is_empty() && validate_inputs(&data.tables, player, &items, &all, &recipe, &mut [Entry::default(); 3]);
        fits.then_some(items).ok_or_else(|| "the ingredients do not go together".to_owned())
    }

    fn ingredient(&mut self, player: &CubePlayer, recipe: &Recipe, slot: usize) -> Option<Item> {
        let data = Arc::clone(&self.data);
        let tables = &data.tables;
        let input = recipe.inputs[slot];
        let class = i32::from(input.class);
        let mut classes: Vec<i32> = if input.flags & input_flag::ITEM != 0 && input.class != 0xFFFF {
            vec![class]
        } else {
            (0..tables.items.len() as i32).filter(|&id| input.flags & input_flag::ITEM != 0 || tables.is_a(id, class)).collect()
        };
        // Items that drop come before those that only recipes make.
        classes.sort_by_key(|&id| tables.item(id).is_none_or(|row| !row.spawnable()));
        classes.truncate(CLASSES);
        let mut single = recipe.clone();
        single.inputs[slot].quantity = 1;
        for turn in 0..ROLLS.max(classes.len()) {
            let class = *classes.get(turn % classes.len().max(1))?;
            let Some(mut item) = self.try_ingredient(tables, player, input, class) else { continue };
            if slot == 0 {
                give_wanted_stat(tables, recipe, &mut item);
            }
            if match_input(tables, player, std::slice::from_ref(&item), &[0], &single, slot, &mut [Entry::default(); 3], &mut [false; USED_FLAGS]) {
                return Some(item);
            }
            self.replenish_timers.remove(&item.guid);
        }
        None
    }

    fn try_ingredient(&mut self, tables: &ItemTables, player: &CubePlayer, input: CubeInput, class: i32) -> Option<Item> {
        let named = input.flags & input_flag::NAMED != 0;
        let (row, flags) = if named { (i32::from(input.unique_id), CTX_FORCE_NAMED_ROW as i32) } else { (-1, 0) };
        let wanted = if input.quality == 0 { quality::NORMAL } else { i32::from(input.quality) };
        // A named row may belong to a base of Hell only.
        let difficulty = if named { 2 } else { player.difficulty };
        let ctx = generate::drop_context(class, wanted, row, flags, -1, player.level.max(1), (0, 0), player.expansion, difficulty);
        let mut item = self.generate_ground_item(&ctx)?;
        if input.flags & input_flag::ETH != 0 && item.flags & flag::ETHEREAL == 0 {
            item.flags |= flag::ETHEREAL;
            generate::apply_ethereal_bonus(tables, &mut item);
        }
        if input.flags & input_flag::SOCK != 0 && item_stat(&item, StatRead::Current, stat::ITEM_NUMSOCKETS) == 0 {
            let sockets = i32::from(generate::max_sock_count(tables, &item));
            item.flags |= flag::SOCKETED;
            generate::set_socket_count(tables, &mut item, sockets);
        }
        item.flags |= flag::IDENTIFIED;
        Some(item)
    }

    /// Makes what the recipe makes, without its ingredients.
    pub(crate) fn recipe_results(&mut self, client: usize, player: &CubePlayer, host: &mut dyn CubeHost, index: usize) -> Result<Transmute, String> {
        let recipe = self.recipe(index)?;
        let changes_input = |out: &CubeOutput| matches!(out.kind, kind::USE_ITEM | kind::USE_TYPE | kind::CLONE_ITEM) || out.flags & output_flag::MOD != 0;
        if recipe.outputs.iter().any(changes_input) {
            return Err("this recipe changes an ingredient, so it needs one".to_owned());
        }
        if !self.inventory(client).items.iter().any(|item| item.code == CUBE_CODE) {
            return Err("the hero has no cube".to_owned());
        }
        let entry = Entry { unit: None, class_id: -1, item_level: player.level };
        let mut result = self.generate_output(client, player, host, index, &[entry; 3], &[]);
        result.recipe = Some(index);
        if result.outputs.is_empty() && !result.special.iter().any(|&(_, opened)| opened) {
            return Err("nothing was made; the cube may be full".to_owned());
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::esr_data_tests::{DATA, Host};

    fn hero() -> CubePlayer {
        CubePlayer { perks: 0, guid: 1, class_id: 0, level: 99, difficulty: 2, expansion: true, item_format: 0x65, ladder_excluded: false }
    }

    /// Every hundredth of the 20,000 recipes. What it takes makes it work in a cube.
    #[test]
    #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
    fn esr_data_ingredients_make_their_recipe_work() {
        let (mut tried, mut failed) = (0, Vec::new());
        for index in (0..DATA.cube_recipes.len()).step_by(100) {
            if DATA.cube_recipes[index].enabled == 0 {
                continue;
            }
            let mut loot = Loot::new(Arc::clone(&DATA), 1);
            tried += 1;
            match loot.recipe_ingredients(&hero(), index) {
                Ok(items) => assert!(items.len() >= usize::from(DATA.cube_recipes[index].num_inputs), "recipe {index}"),
                Err(why) => failed.push((index, why)),
            }
        }
        println!("ESR DATA {tried} recipes tried, without ingredients: {failed:?}");
        assert!(tried > 150 && failed.len() * 20 < tried, "{failed:?}");
    }

    #[test]
    #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
    fn esr_data_results_need_no_ingredients() {
        let fresh = |out: &CubeOutput| out.kind == kind::ITEM && out.flags & output_flag::MOD == 0;
        let index = DATA.cube_recipes.iter().position(|r| fresh(&r.outputs[0]) && r.outputs[0].quantity <= 1 && r.outputs[1..].iter().all(|out| out.kind == 0)).unwrap();
        let mut loot = Loot::new(Arc::clone(&DATA), 1);
        loot.set_native_inventory_owner(0, 0, 3).unwrap();
        assert_eq!(loot.recipe_results(0, &hero(), &mut Host, index).unwrap_err(), "the hero has no cube");
        let cube = crate::item::item_save_replenish_tests::make_item(&DATA.tables, 900, b"box ", mode::CONTAINER, 0, 0);
        loot.inventory(0).items.push(cube);
        let made = loot.recipe_results(0, &hero(), &mut Host, index).unwrap();
        assert_eq!(made.outputs.len(), 1);
        let class = i32::from(DATA.cube_recipes[index].outputs[0].class);
        assert!(loot.inventory(0).items.iter().any(|item| item.class_id == class && item.page == PAGE_CUBE));
        let changing = DATA.cube_recipes.iter().position(|r| r.outputs[0].kind == kind::USE_ITEM).unwrap();
        assert!(loot.recipe_results(0, &hero(), &mut Host, changing).is_err());
    }
}
