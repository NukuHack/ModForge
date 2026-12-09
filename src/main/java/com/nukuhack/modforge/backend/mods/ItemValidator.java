package com.nukuhack.modforge.backend.mods;

import java.util.*;
import java.util.regex.Pattern;

/** Checks mod items against the game's own item schema before export (see {@link ItemCatalog}). */
public final class ItemValidator {
	
	public enum Severity { ERROR, WARNING }
	
	public record Issue(Severity severity, String check, String message, String attribute) {
		@Override public String toString() { return "[" + check + "] " + message; }
	}
	
	static final Pattern NCNAME = Pattern.compile("^[A-Za-z_][A-Za-z0-9_.\\-]*$");
	static final Pattern GUID = Pattern.compile("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$");
	
	private ItemValidator() {}
	
	public static boolean hasErrors(Collection<Issue> issues) {
		return issues.stream().anyMatch(i -> i.severity() == Severity.ERROR);
	}
	
	/**
	 * @param tag   XML element name of the item type, e.g. {@code MeleeWeapon}
	 * @param attrs the item's XML attributes (including {@code Id} and {@code Name})
	 */
	public static List<Issue> validate(String tag, Map<String, String> attrs, ItemCatalog catalog) {
		var out = new ArrayList<Issue>();
		if (catalog == null) {
			out.add(err("Game data", "Game data is not available. Set the KCD2 install folder in Settings.", ""));
			return out;
		}
		var schema = catalog.schema(tag);
		if (schema == null) {
			out.add(err("Item type", "'" + tag + "' is not an item type of this game version.", ""));
			return out;
		}
		String guid = attrs.getOrDefault("Id", "");
		String name = attrs.getOrDefault("Name", "");
		
		if (! GUID.matcher(guid).matches())
			out.add(err("GUID", "'" + guid + "' is not a canonical lowercase GUID.", "Id"));
		if (! NCNAME.matcher(name).matches())
			out.add(err("Name", "Internal name '" + name + "' may only contain letters, digits, '_', '-' and '.'.", "Name"));
		
		var vanilla = catalog.item(guid);
		if (vanilla != null) { // override of a game item
			if (! vanilla.tag().equals(tag))
				out.add(err("Override", "The original item is a " + vanilla.tag() + ", not a " + tag + ".", ""));
		} else { // new item
			var clash = catalog.byName(name);
			if (clash != null)
				out.add(err("Name", "Internal name '" + name + "' is already used by the vanilla item " + clash.guid() + ".", "Name"));
		}
		
		for (String a : attrs.keySet())
			if (! schema.attrs.containsKey(a))
				out.add(err("Schema", "'" + a + "' is not a valid attribute for " + tag + ". The game would refuse to load the item table.", a));
		for (String req : schema.required())
			if (attrs.getOrDefault(req, "").isBlank())
				out.add(err("Schema", "Required attribute '" + req + "' is missing.", req));
		
		attrs.forEach((a, v) -> {
			var spec = schema.attrs.get(a);
			if (spec == null || a.equals("Id") || a.equals("Name")) return;
			String label = FieldInfo.of(a).label();
			if (spec.isBool()) {
				if (! v.equals("true") && ! v.equals("false")) out.add(err("Value", label + " must be true or false.", a));
				return;
			}
			if (spec.numeric != null) {
				double d;
				try { d = Double.parseDouble(v); }
				catch (NumberFormatException e) { out.add(err("Value", label + " must be a number, got '" + v + "'.", a)); return; }
				if (spec.numeric.equals("int") && d != Math.rint(d)) out.add(err("Value", label + " must be a whole number.", a));
				if (spec.hi != null && d > spec.hi) out.add(warn("Balance", label + " " + v + " is above the highest vanilla value (" + fmt(spec.hi) + ").", a));
				if (spec.lo != null && d < spec.lo) out.add(warn("Balance", label + " " + v + " is below the lowest vanilla value (" + fmt(spec.lo) + ").", a));
				return;
			}
			if ("NCName".equals(spec.xsdType) && ! v.isEmpty() && ! NCNAME.matcher(v).matches())
				out.add(err("Value", label + " contains characters the game does not accept: '" + v + "'.", a));
		});
		return out;
	}
	
	/** Cross-item checks inside one mod: duplicate GUIDs / names. Items are (tag, attrs) pairs. */
	public static List<Issue> validateMod(List<Map<String, String>> items) {
		var out = new ArrayList<Issue>();
		var guids = new HashMap<String, String>();
		var names = new HashMap<String, String>();
		for (var a : items) {
			String guid = a.getOrDefault("Id", ""), name = a.getOrDefault("Name", "");
			if (guids.containsKey(guid)) out.add(err("Duplicate", "'" + name + "' and '" + guids.get(guid) + "' share a GUID.", "Id"));
			if (names.containsKey(name.toLowerCase(Locale.ROOT))) out.add(err("Duplicate", "'" + name + "' and '" + names.get(name.toLowerCase(Locale.ROOT)) + "' share an internal name.", "Name"));
			guids.put(guid, name);
			names.put(name.toLowerCase(Locale.ROOT), name);
		}
		return out;
	}
	
	private static String fmt(double d) { return d == Math.rint(d) ? Long.toString((long) d) : Double.toString(d); }
	private static Issue err(String c, String m, String a) { return new Issue(Severity.ERROR, c, m, a); }
	private static Issue warn(String c, String m, String a) { return new Issue(Severity.WARNING, c, m, a); }
}
