package com.nukuhack.modforge.backend.mods;

import java.util.*;

/**
 * Editor presentation of item attributes: friendly label, group, help text and unit conversion
 * (e.g. prices are stored in decigroschen but shown in groschen). Taken from KCD2 ModMaster.
 */
public record FieldInfo(String label, String group, String help, double scale, String unit) {
	
	public static final List<String> GROUP_ORDER = List.of("Combat", "Protection", "Consumable", "Requirements",
			"Durability", "Economy", "Appearance", "Model & Visuals", "Other");
	
	private static final Map<String, FieldInfo> TABLE = build();
	
	public static FieldInfo of(String attribute) {
		return TABLE.getOrDefault(attribute, new FieldInfo(attribute, "Other", "", 1.0, ""));
	}
	
	/** stored value → value shown in the editor */
	public String toDisplay(String stored) {
		if (scale == 1.0) return stored;
		try { return trim(Double.parseDouble(stored) / scale); } catch (NumberFormatException e) { return stored; }
	}
	
	/** value typed in the editor → value to store */
	public String toStored(String shown) {
		if (scale == 1.0) return shown;
		try { return trim(Double.parseDouble(shown) * scale); } catch (NumberFormatException e) { return shown; }
	}
	
	private static String trim(double d) {
		return d == Math.rint(d) ? Long.toString((long) d) : new java.math.BigDecimal(d).setScale(6, java.math.RoundingMode.HALF_UP).stripTrailingZeros().toPlainString();
	}
	
	private static void put(Map<String, FieldInfo> m, String attr, String label, String group, String help, double scale, String unit) {
		m.put(attr, new FieldInfo(label, group, help, scale, unit));
	}
	
	private static Map<String, FieldInfo> build() {
		var m = new HashMap<String, FieldInfo>();
		put(m, "Attack", "Attack", "Combat", "Base damage at full condition.", 1.0, "");
		put(m, "AttackModStab", "Stab multiplier", "Combat", "Share of Attack applied as stab damage.", 1.0, "");
		put(m, "AttackModSlash", "Slash multiplier", "Combat", "Share of Attack applied as slash damage.", 1.0, "");
		put(m, "AttackModSmash", "Blunt multiplier", "Combat", "Share of Attack applied as blunt damage.", 1.0, "");
		put(m, "AttackStab", "Stab damage", "Combat", "", 1.0, "");
		put(m, "AttackSlash", "Slash damage", "Combat", "", 1.0, "");
		put(m, "AttackSmash", "Blunt damage", "Combat", "", 1.0, "");
		put(m, "Defense", "Parry defense", "Combat", "Defense while blocking with this weapon.", 1.0, "");
		put(m, "Power", "Draw power", "Combat", "Projectile power of a bow or crossbow.", 1.0, "");
		put(m, "PowerMod", "Power modifier", "Combat", "", 1.0, "");
		put(m, "LimbResistance", "Limb resistance", "Combat", "", 1.0, "");
		put(m, "Class", "Weapon class", "Combat", "Row in weapon_class.xml, e.g. 4 = longsword.", 1.0, "");
		put(m, "SubClass", "Weapon subclass", "Combat", "Row in weapon_sub_class.xml.", 1.0, "");
		put(m, "RpgWeight", "RPG weight", "Combat", "", 1.0, "");
		put(m, "DefenseStab", "Stab defense", "Protection", "", 1.0, "");
		put(m, "DefenseSlash", "Slash defense", "Protection", "", 1.0, "");
		put(m, "DefenseSmash", "Blunt defense", "Protection", "", 1.0, "");
		put(m, "Noise", "Noise", "Protection", "How loud the piece is when moving (0-1).", 1.0, "");
		put(m, "VisorTypeId", "Visor type", "Protection", "", 1.0, "");
		put(m, "NumberOfQuickSlots", "Quick slots", "Protection", "", 1.0, "");
		put(m, "HealthBenefit", "Health", "Consumable", "", 1.0, "");
		put(m, "NutritionBenefit", "Nutrition", "Consumable", "", 1.0, "");
		put(m, "RefreshBenefit", "Energy", "Consumable", "", 1.0, "");
		put(m, "AlcoholContent", "Alcohol", "Consumable", "", 1.0, "");
		put(m, "DecayTime", "Decay time", "Consumable", "Hours until the item spoils (0 = never).", 1.0, "");
		put(m, "ShortTermNutritionBenefitRatio", "Short-term nutrition ratio", "Consumable", "", 1.0, "");
		put(m, "Efficiency", "Efficiency", "Consumable", "", 1.0, "");
		put(m, "WeaponChargeCount", "Weapon charges", "Consumable", "", 1.0, "");
		put(m, "AmmoApplyCount", "Ammo charges", "Consumable", "", 1.0, "");
		put(m, "BuffDefinitionId", "Buff GUID", "Consumable", "", 1.0, "");
		put(m, "WeaponBuffDefinitionId", "Weapon buff GUID", "Consumable", "", 1.0, "");
		put(m, "IsDivisible", "Stackable", "Consumable", "", 1.0, "");
		put(m, "StrReq", "Strength", "Requirements", "", 1.0, "");
		put(m, "AgiReq", "Agility", "Requirements", "", 1.0, "");
		put(m, "MaxStatus", "Durability", "Durability", "Maximum condition of the item.", 1.0, "");
		put(m, "MaxQuality", "Max quality", "Durability", "Number of quality tiers (1-4). Keep 1 so the game uses your values exactly; with more tiers, given items arrive at the lowest tier with lower price and damage.", 1.0, "");
		put(m, "IsBreakable", "Can break", "Durability", "", 1.0, "");
		put(m, "BrokenItemClassId", "Broken item GUID", "Durability", "Item that replaces this one when it breaks.", 1.0, "");
		put(m, "Price", "Price", "Economy", "Shown in groschen; stored in decigroschen.", 10.0, "gr");
		put(m, "Weight", "Weight", "Economy", "", 1.0, "kg");
		put(m, "DisplayInShop", "Sold in shops", "Economy", "", 1.0, "");
		put(m, "IsQuestItem", "Quest item", "Economy", "", 1.0, "");
		put(m, "PickpocketInPouch", "Pickpocketable", "Economy", "", 1.0, "");
		put(m, "Charisma", "Charisma", "Appearance", "", 1.0, "");
		put(m, "Visibility", "Visibility", "Appearance", "", 1.0, "");
		put(m, "Conspicuousness", "Conspicuousness", "Appearance", "", 1.0, "");
		put(m, "SocialClassId", "Social class", "Appearance", "", 1.0, "");
		put(m, "WealthLevel", "Wealth level", "Appearance", "", 1.0, "");
		put(m, "RPGBuffWeight", "Buff weight", "Appearance", "", 1.0, "");
		put(m, "VisibilityCoef", "Visibility coefficient", "Appearance", "", 1.0, "");
		put(m, "FadeCoef", "Fade coefficient", "Appearance", "", 1.0, "");
		put(m, "Model", "Model", "Model & Visuals", "CGF path relative to Objects/.", 1.0, "");
		put(m, "Material", "Material", "Model & Visuals", "", 1.0, "");
		put(m, "Clothing", "Clothing / scabbard", "Model & Visuals", "", 1.0, "");
		put(m, "IconId", "Inventory icon", "Model & Visuals", "", 1.0, "");
		put(m, "UiSound", "Inventory sound", "Model & Visuals", "", 1.0, "");
		return Collections.unmodifiableMap(m);
	}
}
