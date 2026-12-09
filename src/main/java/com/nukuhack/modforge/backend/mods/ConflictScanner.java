package com.nukuhack.modforge.backend.mods;

import java.io.IOException;
import java.nio.file.*;
import java.util.*;
import java.util.regex.Pattern;
import java.util.stream.Stream;
import java.util.zip.ZipFile;

/**
 * Mod conflict checker: finds files that are shipped by more than one installed mod (local {@code Mods/} folder and
 * Steam Workshop). The last mod loaded wins for such a file, so overlaps are the usual reason two mods "don't work
 * together". It is a rough guide – overlapping files are not always incompatible.
 * <p>
 * Behaviour follows KCD2 Mod Conflict Checker: it looks inside every {@code .pak}, ignores folders containing
 * {@code ptf}, and ignores paks that only hold {@code *__*.xml} patch tables (those are merged by the game).
 */
public final class ConflictScanner {
	
	public static final String KCD2_WORKSHOP_ID = "1771300";
	
	public enum Source {
		LOCAL("Local"), WORKSHOP("Workshop");
		public final String label;
		Source(String label) { this.label = label; }
	}
	
	public record Root(Path dir, Source source) {}
	
	/** One installed mod folder. Identity is (source, folder); {@code name} is only for display. */
	public record Mod(Source source, String folder, String name) {}
	
	/** Resolves the display name of a mod folder. */
	@FunctionalInterface
	public interface NameResolver {
		String resolve(Path modDir, Source source, String folder);
	}
	
	public static final class Result {
		/** label of every scanned pak, e.g. {@code [Local] Cool Mod (extra)} */
		public final List<String> scannedPaks = new ArrayList<>();
		/** labels of mods that contributed at least one file, sorted */
		public final List<String> modLabels = new ArrayList<>();
		/** internal file → labels of the mods that ship it (≥2, sorted) */
		public final Map<String, List<String>> conflicts = new TreeMap<>();
		/** problems that did not stop the scan (unreadable paks, …) */
		public final List<String> warnings = new ArrayList<>();
	}
	
	private static final Pattern NAME_TAG = Pattern.compile("<name>(.*?)</name>", Pattern.CASE_INSENSITIVE | Pattern.DOTALL);
	
	private ConflictScanner() {}
	
	/** {@code <steamapps>/workshop/content/1771300} for a game installed in {@code <steamapps>/common/<game>}. */
	public static Optional<Path> workshopDir(Path gameDir) {
		if (gameDir == null) return Optional.empty();
		Path common = gameDir.toAbsolutePath().normalize().getParent();
		if (common == null || common.getParent() == null) return Optional.empty();
		Path steamapps = common.getParent();
		if (! "common".equalsIgnoreCase(String.valueOf(common.getFileName()))) return Optional.empty();
		Path ws = steamapps.resolve("workshop").resolve("content").resolve(KCD2_WORKSHOP_ID);
		return Files.isDirectory(ws) ? Optional.of(ws) : Optional.empty();
	}
	
	/** The roots to scan for a game folder: its Mods folder plus the Workshop folder when present. */
	public static List<Root> rootsFor(Path gameDir) {
		var roots = new ArrayList<Root>();
		roots.add(new Root(gameDir.resolve("Mods"), Source.LOCAL));
		workshopDir(gameDir).ifPresent(w -> roots.add(new Root(w, Source.WORKSHOP)));
		return roots;
	}
	
	/** Name from {@code mod.manifest} ({@code <name>}), or null. Regex on purpose: broken manifests are common. */
	public static String manifestName(Path modDir) {
		Path mf = modDir.resolve("mod.manifest");
		if (! Files.isRegularFile(mf)) return null;
		try {
			var m = NAME_TAG.matcher(Files.readString(mf, java.nio.charset.StandardCharsets.UTF_8));
			if (m.find()) {
				String n = m.group(1).replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
						.replace("&quot;", "\"").replace("&apos;", "'").trim();
				return n.isEmpty() ? null : n;
			}
		} catch (IOException | RuntimeException ignored) { /* unreadable → fall through */ }
		return null;
	}
	
	/** Default naming: manifest name, else folder (local) / "Workshop &lt;id&gt;". */
	public static String fallbackName(Source source, String folder) {
		return source == Source.LOCAL ? folder : "Workshop " + folder;
	}
	
	public static NameResolver manifestOnly() {
		return (dir, source, folder) -> {
			String n = manifestName(dir);
			return n != null ? n : fallbackName(source, folder);
		};
	}
	
	// ── scanning ───────────────────────────────────────────────────────────
	
	public static Result scan(List<Root> roots, NameResolver names) {
		var result = new Result();
		var files = new HashMap<String, LinkedHashSet<Mod>>();
		var contributing = new LinkedHashSet<Mod>();
		var pakEntries = new ArrayList<Object[]>(); // [Mod, pakName]
		
		for (Root root : roots) {
			if (! Files.isDirectory(root.dir())) continue;
			List<Path> dirs;
			try (Stream<Path> s = Files.list(root.dir())) {
				dirs = s.filter(Files::isDirectory).sorted().toList();
			} catch (IOException e) {
				result.warnings.add("Cannot read " + root.dir() + ": " + e.getMessage());
				continue;
			}
			for (Path dir : dirs) {
				String folder = dir.getFileName().toString();
				if (folder.toLowerCase(Locale.ROOT).contains("ptf")) continue;
				List<Path> paks;
				try (Stream<Path> s = Files.walk(dir)) {
					paks = s.filter(p -> Files.isRegularFile(p) && p.getFileName().toString().toLowerCase(Locale.ROOT).endsWith(".pak")).sorted().toList();
				} catch (IOException e) {
					result.warnings.add("Cannot read " + dir + ": " + e.getMessage());
					continue;
				}
				if (paks.isEmpty()) continue;
				Mod mod = null;
				for (Path pak : paks) {
					List<String> entries = entriesOf(pak, result);
					if (entries.isEmpty() || isMergedPatchTable(entries)) continue;
					if (mod == null) mod = new Mod(root.source(), folder, names.resolve(dir, root.source(), folder));
					contributing.add(mod);
					pakEntries.add(new Object[]{mod, stripExt(pak.getFileName().toString())});
					for (String e : entries) files.computeIfAbsent(e, k -> new LinkedHashSet<>()).add(mod);
				}
			}
		}
		
		var labels = labelsFor(contributing);
		var perPak = new TreeSet<String>();
		for (var pe : pakEntries) {
			Mod m = (Mod) pe[0];
			String pakName = (String) pe[1];
			String label = labels.get(m);
			boolean same = pakName.replace(" ", "").toLowerCase(Locale.ROOT).contains(m.name().replace(" ", "").toLowerCase(Locale.ROOT));
			perPak.add(same ? label : label + " (" + pakName + ")");
		}
		result.scannedPaks.addAll(perPak);
		result.modLabels.addAll(new TreeSet<>(labels.values()));
		files.forEach((file, mods) -> {
			if (mods.size() > 1)
				result.conflicts.put(file, mods.stream().map(labels::get).sorted().toList());
		});
		return result;
	}
	
	/** {@code [Local] Name}; mods whose labels would collide get their folder appended. */
	static Map<Mod, String> labelsFor(Collection<Mod> mods) {
		var count = new HashMap<String, Integer>();
		for (Mod m : mods) count.merge(base(m), 1, Integer::sum);
		var out = new LinkedHashMap<Mod, String>();
		for (Mod m : mods) out.put(m, count.get(base(m)) > 1 ? base(m) + " {" + m.folder() + "}" : base(m));
		return out;
	}
	
	private static String base(Mod m) { return "[" + m.source().label + "] " + m.name(); }
	
	/** Paks that only contain {@code *__*.xml} tables are merged by the game, so they never "overwrite" anything. */
	static boolean isMergedPatchTable(List<String> entries) {
		return entries.stream().allMatch(e -> e.endsWith(".xml") && baseName(e).contains("__"));
	}
	
	private static String baseName(String path) { return path.substring(path.lastIndexOf('/') + 1); }
	private static String stripExt(String n) { int d = n.lastIndexOf('.'); return d > 0 ? n.substring(0, d) : n; }
	
	private static List<String> entriesOf(Path pak, Result result) {
		var out = new ArrayList<String>();
		try (var zip = new ZipFile(pak.toFile())) {
			for (var e : Collections.list(zip.entries())) {
				if (e.isDirectory()) continue;
				String n = e.getName().replace('\\', '/').toLowerCase(Locale.ROOT);
				if (! n.endsWith("/")) out.add(n);
			}
		} catch (IOException | RuntimeException ex) {
			result.warnings.add("Cannot read " + pak.getFileName() + ": " + ex.getMessage());
		}
		return out;
	}
}
