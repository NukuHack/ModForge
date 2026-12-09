package com.nukuhack.modforge.backend.mods;

import java.io.IOException;
import java.io.Reader;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/**
 * Per-savefile mod loadouts (five slots, like the original ModForge) and the game's {@code mod_order.txt}.
 * The order inside a slot is the load order that gets written.
 */
public final class Loadouts {
	
	public static final int SLOT_COUNT = 5;
	public static final List<String> SLOTS = List.of("Savefile 1", "Savefile 2", "Savefile 3", "Savefile 4", "Savefile 5");
	
	private final Map<String, List<String>> slots = new LinkedHashMap<>();
	
	public Loadouts() {
		for (String s : SLOTS) slots.put(s, new ArrayList<>());
	}
	
	public List<String> get(String slot) { return Collections.unmodifiableList(list(slot)); }
	
	private List<String> list(String slot) {
		var l = slots.get(slot);
		if (l == null) throw new IllegalArgumentException("Unknown slot: " + slot);
		return l;
	}
	
	/** @return false if the mod is already in the slot */
	public boolean add(String slot, String modId) {
		if (modId == null || modId.isBlank()) return false;
		var l = list(slot);
		if (l.contains(modId)) return false;
		l.add(modId);
		return true;
	}
	
	public boolean remove(String slot, String modId) { return list(slot).remove(modId); }
	public void clear(String slot) { list(slot).clear(); }
	
	public boolean move(String slot, String modId, int delta) {
		var l = list(slot);
		int i = l.indexOf(modId), j = i + delta;
		if (i < 0 || j < 0 || j >= l.size()) return false;
		Collections.swap(l, i, j);
		return true;
	}
	
	/** Removes ids of mods that no longer exist (the original did this when a slot was opened). */
	public int prune(Collection<String> knownModIds) {
		int removed = 0;
		for (var l : slots.values()) {
			int before = l.size();
			l.removeIf(id -> ! knownModIds.contains(id));
			removed += before - l.size();
		}
		return removed;
	}
	
	// ── persistence ────────────────────────────────────────────────────────
	
	public void save(Path file) throws IOException {
		var p = new Properties();
		slots.forEach((slot, ids) -> p.setProperty(slot, String.join("\n", ids)));
		if (file.getParent() != null) Files.createDirectories(file.getParent());
		Path tmp = file.resolveSibling(file.getFileName() + ".tmp");
		try (Writer w = Files.newBufferedWriter(tmp, StandardCharsets.UTF_8)) {
			p.store(w, "ModForge loadouts (one mod id per line)");
		}
		Files.move(tmp, file, StandardCopyOption.REPLACE_EXISTING);
	}
	
	public static Loadouts load(Path file) {
		var result = new Loadouts();
		if (! Files.isRegularFile(file)) return result;
		var p = new Properties();
		try (Reader r = Files.newBufferedReader(file, StandardCharsets.UTF_8)) {
			p.load(r);
		} catch (IOException | IllegalArgumentException e) {
			return result; // corrupt file → start empty instead of crashing the UI
		}
		for (String slot : SLOTS) {
			String v = p.getProperty(slot, "");
			for (String id : v.split("\n")) result.add(slot, id.trim());
		}
		return result;
	}
	
	// ── mod_order.txt ──────────────────────────────────────────────────────
	
	/** Writes {@code <modsDir>/mod_order.txt} (one id per line) atomically. */
	public static Path writeModOrder(Path modsDir, List<String> modIds) throws IOException {
		Files.createDirectories(modsDir);
		Path target = modsDir.resolve("mod_order.txt");
		Path tmp = modsDir.resolve("mod_order.txt.tmp");
		Files.write(tmp, modIds.isEmpty() ? new byte[0] : (String.join("\n", modIds) + "\n").getBytes(StandardCharsets.UTF_8));
		Files.move(tmp, target, StandardCopyOption.REPLACE_EXISTING);
		return target;
	}
	
	// ── buff-parameter preview ─────────────────────────────────────────────
	
	public record Param(String key, String operation, double value) {}
	
	/**
	 * Sums the values of equal (key, operation) pairs across all mods of a loadout.
	 * (The original summed by key only, which wrongly merged e.g. {@code +5} with {@code ×1.1}.)
	 */
	public static List<Param> aggregate(Iterable<Param> params) {
		var sums = new LinkedHashMap<String, Param>();
		for (Param p : params) {
			if (p == null) continue;
			sums.merge(p.key() + '\u0000' + p.operation(), p, (a, b) -> new Param(a.key(), a.operation(), a.value() + b.value()));
		}
		return List.copyOf(sums.values());
	}
}
