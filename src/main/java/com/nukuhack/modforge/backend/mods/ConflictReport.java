package com.nukuhack.modforge.backend.mods;

import java.util.*;

/** Whitelist filtering, grouping and text rendering of a {@link ConflictScanner.Result}. */
public final class ConflictReport {
	
	/** Mods that share exactly this set of files. */
	public record Group(List<String> mods, List<String> files) {}
	
	public final int modsScanned;
	public final List<Group> groups;
	public final int conflictingFiles;
	public final int conflictingMods;
	/** files hidden because at least one involved mod is whitelisted */
	public final int hiddenFiles;
	public final List<String> allMods;
	private final Set<String> whitelist;
	
	private ConflictReport(ConflictScanner.Result r, Set<String> whitelist) {
		this.whitelist = whitelist;
		this.modsScanned = r.scannedPaks.size();
		this.allMods = List.copyOf(r.modLabels);
		var byMods = new LinkedHashMap<List<String>, List<String>>();
		int hidden = 0, shown = 0;
		var mods = new TreeSet<String>();
		for (var e : r.conflicts.entrySet()) {
			if (e.getValue().stream().anyMatch(whitelist::contains)) { hidden++; continue; }
			shown++;
			mods.addAll(e.getValue());
			byMods.computeIfAbsent(e.getValue().stream().sorted().toList(), k -> new ArrayList<>()).add(e.getKey());
		}
		var list = new ArrayList<Group>();
		byMods.forEach((m, f) -> list.add(new Group(m, f.stream().sorted().toList())));
		list.sort(Comparator.<Group>comparingInt(g -> -g.files().size()).thenComparing(g -> String.join("\n", g.mods())));
		this.groups = List.copyOf(list);
		this.hiddenFiles = hidden;
		this.conflictingFiles = shown;
		this.conflictingMods = mods.size();
	}
	
	/** A conflict is hidden when <i>any</i> mod involved is whitelisted (same as the original tool). */
	public static ConflictReport of(ConflictScanner.Result result, Collection<String> whitelist) {
		return new ConflictReport(result, new HashSet<>(whitelist));
	}
	
	public String toText(String generatedAt) {
		var sb = new StringBuilder();
		sb.append("KCD2 Mod Conflict Report\n");
		sb.append("Date: ").append(generatedAt).append('\n');
		sb.append("Mods scanned: ").append(modsScanned).append('\n');
		sb.append("Conflicts: ").append(conflictingFiles).append(" files\n");
		if (hiddenFiles > 0) sb.append("Hidden by whitelist: ").append(hiddenFiles).append(" files\n");
		sb.append("-".repeat(60)).append("\n\n");
		if (groups.isEmpty()) {
			sb.append("No conflicts detected.\n\nScanned mods:\n");
			for (String m : allMods) sb.append("  - ").append(m).append(whitelist.contains(m) ? "  (whitelisted)" : "").append('\n');
			return sb.toString();
		}
		sb.append(conflictingMods).append(" conflicting mods, ").append(conflictingFiles).append(" overlapping files\n\n");
		int n = 0;
		for (Group g : groups) {
			sb.append("-".repeat(60)).append("\nConflict group #").append(++n).append('\n');
			for (String m : g.mods()) sb.append("  > ").append(m).append('\n');
			sb.append("\n  Overlapping files (").append(g.files().size()).append("):\n");
			for (String f : g.files()) sb.append("    ").append(f).append('\n');
			sb.append('\n');
		}
		return sb.toString();
	}
}
