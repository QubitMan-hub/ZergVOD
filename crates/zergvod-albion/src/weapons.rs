//! What players call the weapons. The data of the game has other names for many of them.

use crate::format::written_out;

/// The name of an item without its tier, such as `MAIN_RAPIER_MORGANA`.
pub(crate) fn weapon_name(item: &str) -> Option<&'static str> {
    let known = NAMES.iter().find(|(id, _)| *id == item);
    known.map(|(_, name)| *name)
}

/// ZergVOD 4 saved `Rapier Morgana` for a Bloodletter. It left out whether a weapon takes one hand
/// or two, so a few of its names fit two weapons and stay as they are.
pub(crate) fn known_as(name: &str) -> String {
    let mut fitting = NAMES.iter().filter(|(id, _)| written_out(id) == name);
    match (fitting.next(), fitting.next()) {
        (Some((_, known)), None) => (*known).to_string(),
        _ => name.to_string(),
    }
}

const NAMES: [(&str, &str); 136] = [
    ("MAIN_SWORD", "Broadsword"),
    ("2H_CLAYMORE", "Claymore"),
    ("2H_DUALSWORD", "Dual Swords"),
    ("MAIN_SCIMITAR_MORGANA", "Clarent Blade"),
    ("2H_CLEAVER_HELL", "Carving Sword"),
    ("2H_DUALSCIMITAR_UNDEAD", "Galatine Pair"),
    ("2H_CLAYMORE_AVALON", "Kingmaker"),
    ("MAIN_SWORD_CRYSTAL", "Infinity Blade"),
    ("MAIN_AXE", "Battleaxe"),
    ("2H_AXE", "Greataxe"),
    ("2H_HALBERD", "Halberd"),
    ("2H_HALBERD_MORGANA", "Carrioncaller"),
    ("2H_SCYTHE_HELL", "Infernal Scythe"),
    ("2H_DUALAXE_KEEPER", "Bear Paws"),
    ("2H_AXE_AVALON", "Realmbreaker"),
    ("2H_SCYTHE_CRYSTAL", "Crystal Reaper"),
    ("MAIN_MACE", "Mace"),
    ("2H_MACE", "Heavy Mace"),
    ("2H_FLAIL", "Morning Star"),
    ("MAIN_ROCKMACE_KEEPER", "Bedrock Mace"),
    ("MAIN_MACE_HELL", "Incubus Mace"),
    ("2H_MACE_MORGANA", "Camlann Mace"),
    ("2H_DUALMACE_AVALON", "Oathkeepers"),
    ("MAIN_MACE_CRYSTAL", "Dreadstorm Monarch"),
    ("MAIN_HAMMER", "Hammer"),
    ("2H_POLEHAMMER", "Polehammer"),
    ("2H_HAMMER", "Great Hammer"),
    ("2H_HAMMER_UNDEAD", "Tombhammer"),
    ("2H_DUALHAMMER_HELL", "Forge Hammers"),
    ("2H_RAM_KEEPER", "Grovekeeper"),
    ("2H_HAMMER_AVALON", "Hand of Justice"),
    ("2H_HAMMER_CRYSTAL", "Truebolt Hammer"),
    ("2H_KNUCKLES_SET1", "Brawler Gloves"),
    ("2H_KNUCKLES_SET2", "Battle Bracers"),
    ("2H_KNUCKLES_SET3", "Spiked Gauntlets"),
    ("2H_KNUCKLES_KEEPER", "Ursine Maulers"),
    ("2H_KNUCKLES_HELL", "Hellfire Hands"),
    ("2H_KNUCKLES_MORGANA", "Ravenstrike Cestus"),
    ("2H_KNUCKLES_AVALON", "Fists of Avalon"),
    ("2H_KNUCKLES_CRYSTAL", "Forcepulse Bracers"),
    ("MAIN_1HCROSSBOW", "Light Crossbow"),
    ("2H_CROSSBOW", "Crossbow"),
    ("2H_CROSSBOWLARGE", "Heavy Crossbow"),
    ("2H_REPEATINGCROSSBOW_UNDEAD", "Weeping Repeater"),
    ("2H_DUALCROSSBOW_HELL", "Boltcasters"),
    ("2H_CROSSBOWLARGE_MORGANA", "Siegebow"),
    ("2H_CROSSBOW_CANNON_AVALON", "Energy Shaper"),
    ("2H_DUALCROSSBOW_CRYSTAL", "Arclight Blasters"),
    ("2H_BOW", "Bow"),
    ("2H_WARBOW", "Warbow"),
    ("2H_LONGBOW", "Longbow"),
    ("2H_LONGBOW_UNDEAD", "Whispering Bow"),
    ("2H_BOW_HELL", "Wailing Bow"),
    ("2H_BOW_KEEPER", "Bow of Badon"),
    ("2H_BOW_AVALON", "Mistpiercer"),
    ("2H_BOW_CRYSTAL", "Skystrider Bow"),
    ("MAIN_DAGGER", "Dagger"),
    ("2H_DAGGERPAIR", "Dagger Pair"),
    ("2H_CLAWPAIR", "Claws"),
    ("MAIN_RAPIER_MORGANA", "Bloodletter"),
    ("MAIN_DAGGER_HELL", "Demonfang"),
    ("2H_DUALSICKLE_UNDEAD", "Deathgivers"),
    ("2H_DAGGER_KATAR_AVALON", "Bridled Fury"),
    ("2H_DAGGERPAIR_CRYSTAL", "Twin Slayers"),
    ("MAIN_SPEAR", "Spear"),
    ("2H_SPEAR", "Pike"),
    ("2H_GLAIVE", "Glaive"),
    ("MAIN_SPEAR_KEEPER", "Heron Spear"),
    ("2H_HARPOON_HELL", "Spirithunter"),
    ("2H_TRIDENT_UNDEAD", "Trinity Spear"),
    ("MAIN_SPEAR_LANCE_AVALON", "Daybreaker"),
    ("2H_GLAIVE_CRYSTAL", "Rift Glaive"),
    ("2H_QUARTERSTAFF", "Quarterstaff"),
    ("2H_IRONCLADEDSTAFF", "Iron-clad Staff"),
    ("2H_DOUBLEBLADEDSTAFF", "Double Bladed Staff"),
    ("2H_COMBATSTAFF_MORGANA", "Black Monk Staff"),
    ("2H_TWINSCYTHE_HELL", "Soulscythe"),
    ("2H_ROCKSTAFF_KEEPER", "Staff of Balance"),
    ("2H_QUARTERSTAFF_AVALON", "Grailseeker"),
    ("2H_DOUBLEBLADEDSTAFF_CRYSTAL", "Phantom Twinblade"),
    ("2H_SHAPESHIFTER_SET1", "Prowling Staff"),
    ("2H_SHAPESHIFTER_SET2", "Rootbound Staff"),
    ("2H_SHAPESHIFTER_SET3", "Primal Staff"),
    ("2H_SHAPESHIFTER_MORGANA", "Bloodmoon Staff"),
    ("2H_SHAPESHIFTER_HELL", "Hellspawn Staff"),
    ("2H_SHAPESHIFTER_KEEPER", "Earthrune Staff"),
    ("2H_SHAPESHIFTER_AVALON", "Lightcaller"),
    ("2H_SHAPESHIFTER_CRYSTAL", "Stillgaze Staff"),
    ("MAIN_NATURESTAFF", "Nature Staff"),
    ("2H_NATURESTAFF", "Great Nature Staff"),
    ("2H_WILDSTAFF", "Wild Staff"),
    ("MAIN_NATURESTAFF_KEEPER", "Druidic Staff"),
    ("2H_NATURESTAFF_HELL", "Blight Staff"),
    ("2H_NATURESTAFF_KEEPER", "Rampant Staff"),
    ("MAIN_NATURESTAFF_AVALON", "Ironroot Staff"),
    ("MAIN_NATURESTAFF_CRYSTAL", "Forgebark Staff"),
    ("MAIN_FIRESTAFF", "Fire Staff"),
    ("2H_FIRESTAFF", "Great Fire Staff"),
    ("2H_INFERNOSTAFF", "Infernal Staff"),
    ("MAIN_FIRESTAFF_KEEPER", "Wildfire Staff"),
    ("2H_FIRESTAFF_HELL", "Brimstone Staff"),
    ("2H_INFERNOSTAFF_MORGANA", "Blazing Staff"),
    ("2H_FIRE_RINGPAIR_AVALON", "Dawnsong"),
    ("MAIN_FIRESTAFF_CRYSTAL", "Flamewalker Staff"),
    ("MAIN_HOLYSTAFF", "Holy Staff"),
    ("2H_HOLYSTAFF", "Great Holy Staff"),
    ("2H_DIVINESTAFF", "Divine Staff"),
    ("MAIN_HOLYSTAFF_MORGANA", "Lifetouch Staff"),
    ("2H_HOLYSTAFF_HELL", "Fallen Staff"),
    ("2H_HOLYSTAFF_UNDEAD", "Redemption Staff"),
    ("MAIN_HOLYSTAFF_AVALON", "Hallowfall"),
    ("2H_HOLYSTAFF_CRYSTAL", "Exalted Staff"),
    ("MAIN_ARCANESTAFF", "Arcane Staff"),
    ("2H_ARCANESTAFF", "Great Arcane Staff"),
    ("2H_ENIGMATICSTAFF", "Enigmatic Staff"),
    ("MAIN_ARCANESTAFF_UNDEAD", "Witchwork Staff"),
    ("2H_ARCANESTAFF_HELL", "Occult Staff"),
    ("2H_ENIGMATICORB_MORGANA", "Malevolent Locus"),
    ("2H_ARCANE_RINGPAIR_AVALON", "Evensong"),
    ("2H_ARCANESTAFF_CRYSTAL", "Astral Staff"),
    ("MAIN_FROSTSTAFF", "Frost Staff"),
    ("2H_FROSTSTAFF", "Great Frost Staff"),
    ("2H_GLACIALSTAFF", "Glacial Staff"),
    ("MAIN_FROSTSTAFF_KEEPER", "Hoarfrost Staff"),
    ("2H_ICEGAUNTLETS_HELL", "Icicle Staff"),
    ("2H_ICECRYSTAL_UNDEAD", "Permafrost Prism"),
    ("MAIN_FROSTSTAFF_AVALON", "Chillhowl"),
    ("2H_FROSTSTAFF_CRYSTAL", "Arctic Staff"),
    ("MAIN_CURSEDSTAFF", "Cursed Staff"),
    ("2H_CURSEDSTAFF", "Great Cursed Staff"),
    ("2H_DEMONICSTAFF", "Demonic Staff"),
    ("MAIN_CURSEDSTAFF_UNDEAD", "Lifecurse Staff"),
    ("2H_SKULLORB_HELL", "Cursed Skull"),
    ("2H_CURSEDSTAFF_MORGANA", "Damnation Staff"),
    ("MAIN_CURSEDSTAFF_AVALON", "Shadowcaller"),
    ("MAIN_CURSEDSTAFF_CRYSTAL", "Rotcaller Staff"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_the_game_and_of_version_4() {
        assert_eq!(weapon_name("MAIN_RAPIER_MORGANA"), Some("Bloodletter"));
        assert_eq!(weapon_name("OFF_SHIELD"), None);
        assert_eq!(known_as("Rapier Morgana"), "Bloodletter");
        assert_eq!(known_as("Bloodletter"), "Bloodletter");
        // The one-handed and the two-handed one.
        assert_eq!(known_as("Hammer"), "Hammer");
    }
}
