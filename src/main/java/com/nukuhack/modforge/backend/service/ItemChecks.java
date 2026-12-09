package com.nukuhack.modforge.backend.service;

import com.nukuhack.modforge.backend.ItemEntry;
import com.nukuhack.modforge.backend.ModData;
import com.nukuhack.modforge.backend.mods.ItemCatalog;
import com.nukuhack.modforge.backend.mods.ItemValidator;
import com.nukuhack.modforge.backend.model.ModItem;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.*;

/** Adapter between the app's {@link ModItem}s and the schema validator ({@link ItemValidator}). */
public final class ItemChecks {
	
	public record Finding(String itemId, ItemValidator.Issue issue) {
		@Override public String toString() { return itemId + ": " + issue; }
	}
	
	private static String cachedKey = "";
	private static ItemCatalog cached;
	
	private ItemChecks() {}
	
	/** Vanilla catalog, re-read only when Tables.pak changed. */
	public static synchronized ItemCatalog catalog(String gameDir) throws IOException {
		Path pak = Path.of(gameDir, ItemCatalog.TABLES_PAK);
		String key = gameDir + "|" + Files.size(pak) + "|" + Files.getLastModifiedTime(pak).toMillis();
		if (cached == null || ! key.equals(cachedKey)) {
			cached = ItemCatalog.load(Path.of(gameDir));
			cachedKey = key;
		}
		return cached;
	}
	
	/** XML attributes of an item as the game would see them. */
	public static Map<String, String> xmlAttributes(ModItem item) {
		var m = new LinkedHashMap<String, String>();
		for (var a : item.getAttributes())
			m.put(a.getName(), a.serialize());
		m.putIfAbsent(item.getIdKey(), item.getId());
		return m;
	}
	
	/** XML element name of the item, or null if it is not a game-item type (perks, buffs, storm, …). */
	public static String xmlTag(ModItem item) {
		try { return ItemEntry.to(item).xmlObjName; } catch (RuntimeException e) { return null; }
	}
	
	/**
	 * Validates every item of the mod whose type is defined in the game's {@code item.xsd}.
	 * Never throws: if the game data cannot be read, one WARNING finding says so.
	 */
	public static List<Finding> check(ModData mod, String gameDir) {
		var out = new ArrayList<Finding>();
		ItemCatalog catalog;
		try {
			catalog = catalog(gameDir);
		} catch (IOException | RuntimeException e) {
			out.add(new Finding("-", new ItemValidator.Issue(ItemValidator.Severity.WARNING, "Game data",
					"Items could not be checked against the game data: " + e.getMessage(), "")));
			return out;
		}
		var all = new ArrayList<Map<String, String>>();
		for (ModItem item : mod.getItems()) {
			String tag = xmlTag(item);
			if (tag == null || catalog.schema(tag) == null)
				continue;
			var attrs = xmlAttributes(item);
			all.add(attrs);
			for (var issue : ItemValidator.validate(tag, attrs, catalog))
				out.add(new Finding(attrs.getOrDefault("Name", item.getId()), issue));
		}
		for (var issue : ItemValidator.validateMod(all))
			out.add(new Finding("-", issue));
		return out;
	}
}
