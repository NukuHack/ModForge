package com.nukuhack.modforge.backend.mods;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/**
 * "Add to Henry's starting inventory": a patch table {@code Libs/Tables/item/InventoryPreset__<modid>.xml} that
 * extends the player preset with one of each chosen item (applies to new games). The chosen item names are kept
 * in a small sidecar file in the mod folder.
 */
public final class StartingInventory {
	public static final String PLAYER_PRESET = "inventory_player_henry";
	public static final String SIDECAR = "modforge-starting-items.txt";
	
	private StartingInventory() {}
	
	public static String tablePath(String modId) { return "Libs/Tables/item/InventoryPreset__" + modId + ".xml"; }
	
	/** @return the XML, or null when the list is empty */
	public static String xml(Collection<String> itemNames) {
		var names = itemNames.stream().filter(n -> n != null && ! n.isBlank()).distinct().sorted().toList();
		if (names.isEmpty()) return null;
		var sb = new StringBuilder("<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n")
				.append("<database xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" name=\"barbora\" xsi:noNamespaceSchemaLocation=\"InventoryPreset.xsd\">\n")
				.append("\t<InventoryPresets version=\"2\">\n")
				.append("\t\t<InventoryPreset Name=\"").append(PLAYER_PRESET).append("\">\n");
		for (String n : names)
			sb.append("\t\t\t<PresetItem Name=\"").append(esc(n)).append("\" Amount=\"1\"/>\n");
		return sb.append("\t\t</InventoryPreset>\n\t</InventoryPresets>\n</database>\n").toString();
	}
	
	/** Writes the patch table below a staging root (the folder that becomes the root of the pak). */
	public static boolean writeTable(Path pakRoot, String modId, Collection<String> itemNames) throws IOException {
		String xml = xml(itemNames);
		if (xml == null) return false;
		Path file = pakRoot.resolve(tablePath(modId));
		Files.createDirectories(file.getParent());
		Files.writeString(file, xml, StandardCharsets.US_ASCII);
		return true;
	}
	
	public static Set<String> read(Path modDir) {
		Path f = modDir.resolve(SIDECAR);
		var out = new TreeSet<String>();
		if (Files.isRegularFile(f)) {
			try { for (String l : Files.readAllLines(f, StandardCharsets.UTF_8)) if (! l.isBlank()) out.add(l.trim()); }
			catch (IOException ignored) {}
		}
		return out;
	}
	
	public static void write(Path modDir, Collection<String> itemNames) throws IOException {
		Path f = modDir.resolve(SIDECAR);
		if (itemNames.isEmpty()) { Files.deleteIfExists(f); return; }
		Files.createDirectories(modDir);
		Files.write(f, (String.join("\n", new TreeSet<>(itemNames)) + "\n").getBytes(StandardCharsets.UTF_8));
	}
	
	private static String esc(String s) {
		return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace("\"", "&quot;");
	}
}
