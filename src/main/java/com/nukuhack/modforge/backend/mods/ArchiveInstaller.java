package com.nukuhack.modforge.backend.mods;

import javax.xml.parsers.DocumentBuilderFactory;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.zip.GZIPInputStream;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

/**
 * Installs a mod from an archive (.zip, .tar, .tar.gz/.tgz, .gz, .7z, .rar) into the game's {@code Mods} folder.
 * <p>
 * Format is detected from the file's magic bytes, not its extension. Everything is first extracted into a
 * staging folder (with zip-slip, entry-count and size protection), then the mod folder(s) – the directory that
 * holds a {@code mod.manifest} – are copied into {@code Mods/}, overwriting same-named files (as the original
 * ModForge did). {@code .7z} and {@code .rar} need the optional libraries handled by {@link ExternalArchives}.
 */
public final class ArchiveInstaller {
	
	public static final String MANIFEST = "mod.manifest";
	static final long MAX_TOTAL_BYTES = 8L << 30;
	static final int MAX_ENTRIES = 200_000;
	
	public interface Sink {
		/** Called for every entry; {@code data} is null for directories. */
		void accept(String name, boolean directory, InputStream data) throws IOException;
	}
	
	private ArchiveInstaller() {}
	
	/** @return names of the mod folders now present in {@code modsDir} */
	public static List<String> install(Path archive, Path modsDir) throws IOException {
		Files.createDirectories(modsDir);
		Path staging = Files.createTempDirectory(modsDir, ".install-");
		try {
			extract(archive, staging);
			return place(staging, modsDir, stem(archive.getFileName().toString()));
		} finally {
			deleteTree(staging);
		}
	}
	
	// ── extraction ─────────────────────────────────────────────────────────
	
	public static void extract(Path archive, Path target) throws IOException {
		Files.createDirectories(target);
		var guard = new Guard(target);
		byte[] magic = new byte[512];
		int n;
		try (var in = Files.newInputStream(archive)) {
			n = in.readNBytes(magic, 0, magic.length);
		}
		if (n >= 4 && magic[0] == 'P' && magic[1] == 'K') {
			try (var in = new BufferedInputStream(Files.newInputStream(archive))) { zip(in, guard); }
		} else if (n >= 2 && (magic[0] & 0xFF) == 0x1F && (magic[1] & 0xFF) == 0x8B) {
			gzip(archive, guard);
		} else if (n >= 6 && magic[0] == '7' && magic[1] == 'z' && (magic[2] & 0xFF) == 0xBC && (magic[3] & 0xFF) == 0xAF) {
			ExternalArchives.sevenZip(archive, guard::accept);
		} else if (n >= 4 && magic[0] == 'R' && magic[1] == 'a' && magic[2] == 'r' && magic[3] == '!') {
			ExternalArchives.rar(archive, guard::accept);
		} else if (n >= 262 && magic[257] == 'u' && magic[258] == 's' && magic[259] == 't' && magic[260] == 'a' && magic[261] == 'r') {
			try (var in = new BufferedInputStream(Files.newInputStream(archive))) { tar(in, guard); }
		} else {
			throw new IOException("Unsupported or corrupt archive (not zip/tar/gz/7z/rar): " + archive.getFileName());
		}
	}
	
	private static void zip(InputStream raw, Sink sink) throws IOException {
		try (var zin = new ZipInputStream(raw, StandardCharsets.UTF_8)) {
			ZipEntry e;
			while ((e = zin.getNextEntry()) != null) {
				sink.accept(e.getName(), e.isDirectory(), e.isDirectory() ? null : zin);
			}
		}
	}
	
	private static void gzip(Path archive, Sink sink) throws IOException {
		try (var in = new BufferedInputStream(new GZIPInputStream(new BufferedInputStream(Files.newInputStream(archive))), 1 << 16)) {
			in.mark(512);
			byte[] head = in.readNBytes(512);
			in.reset();
			boolean isTar = head.length >= 262 && head[257] == 'u' && head[258] == 's' && head[259] == 't' && head[260] == 'a' && head[261] == 'r';
			if (isTar) {
				tar(in, sink);
			} else {
				String name = archive.getFileName().toString();
				if (name.toLowerCase(Locale.ROOT).endsWith(".gz")) name = name.substring(0, name.length() - 3);
				sink.accept(name, false, in);
			}
		}
	}
	
	/** Minimal ustar/GNU/pax reader: regular files, directories, GNU long names, pax {@code path}. */
	static void tar(InputStream in, Sink sink) throws IOException {
		byte[] h = new byte[512];
		String longName = null;
		while (true) {
			if (in.readNBytes(h, 0, 512) < 512) return;
			if (isZero(h)) return;
			String name = cstr(h, 0, 100);
			long size = octal(h, 124, 12);
			char type = (char) (h[156] & 0xFF);
			String prefix = cstr(h, 345, 155);
			if (! prefix.isEmpty() && new String(h, 257, 5, StandardCharsets.US_ASCII).equals("ustar")) name = prefix + "/" + name;
			long padded = (size + 511) / 512 * 512;
			if (type == 'L' || type == 'x' || type == 'g') {
				if (size > (1 << 20)) throw new IOException("tar: oversized header block");
				byte[] meta = in.readNBytes((int) size);
				in.skipNBytes(padded - size);
				if (type == 'L') longName = cstr(meta, 0, meta.length);
				else if (type == 'x') {
					for (String line : new String(meta, StandardCharsets.UTF_8).split("\n")) {
						int sp = line.indexOf(' '), eq = line.indexOf('=');
						if (sp > 0 && eq > sp && line.substring(sp + 1, eq).equals("path")) longName = line.substring(eq + 1);
					}
				}
				continue;
			}
			if (longName != null) { name = longName; longName = null; }
			if (type == '5' || name.endsWith("/")) {
				sink.accept(name, true, null);
				in.skipNBytes(padded);
			} else if (type == '0' || type == '\0' || type == '7') {
				var limited = new BoundedInput(in, size);
				sink.accept(name, false, limited);
				limited.drain();
				in.skipNBytes(padded - size);
			} else {
				in.skipNBytes(padded); // links, devices, … are ignored on purpose
			}
		}
	}
	
	private static final class BoundedInput extends InputStream {
		private final InputStream in; private long left;
		BoundedInput(InputStream in, long size) { this.in = in; this.left = size; }
		@Override public int read() throws IOException { byte[] b = new byte[1]; return read(b, 0, 1) < 0 ? -1 : b[0] & 0xFF; }
		@Override public int read(byte[] b, int off, int len) throws IOException {
			if (left <= 0) return -1;
			int r = in.read(b, off, (int) Math.min(len, left));
			if (r < 0) throw new EOFException("truncated tar entry");
			left -= r; return r;
		}
		void drain() throws IOException { byte[] b = new byte[8192]; while (left > 0) if (read(b, 0, b.length) < 0) break; }
	}
	
	private static boolean isZero(byte[] b) { for (byte x : b) if (x != 0) return false; return true; }
	private static String cstr(byte[] b, int off, int len) {
		int end = off; while (end < off + len && end < b.length && b[end] != 0) end++;
		return new String(b, off, end - off, StandardCharsets.UTF_8);
	}
	private static long octal(byte[] b, int off, int len) {
		if ((b[off] & 0x80) != 0) { long v = 0; for (int i = 1; i < len; i++) v = v << 8 | (b[off + i] & 0xFF); return v; }
		String s = cstr(b, off, len).trim();
		return s.isEmpty() ? 0 : Long.parseLong(s, 8);
	}
	
	/** Writes entries below {@code root}; rejects path traversal and zip bombs. */
	static final class Guard implements Sink {
		private final Path root; private long bytes; private int entries;
		Guard(Path root) { this.root = root.toAbsolutePath().normalize(); }
		@Override public void accept(String name, boolean dir, InputStream data) throws IOException {
			if (++entries > MAX_ENTRIES) throw new IOException("Archive has too many entries");
			String clean = name.replace('\\', '/');
			while (clean.startsWith("/")) clean = clean.substring(1);
			if (clean.isEmpty() || clean.equals(".")) return;
			Path out = root.resolve(clean).normalize();
			if (! out.startsWith(root) || out.equals(root))
				throw new IOException("Blocked unsafe archive entry: " + name);
			if (dir) { Files.createDirectories(out); return; }
			Files.createDirectories(out.getParent());
			try (var os = Files.newOutputStream(out)) {
				byte[] buf = new byte[1 << 16]; int r;
				while ((r = data.read(buf)) > 0) {
					bytes += r;
					if (bytes > MAX_TOTAL_BYTES) throw new IOException("Archive expands beyond the allowed size");
					os.write(buf, 0, r);
				}
			}
		}
	}
	
	// ── locating & placing mods ────────────────────────────────────────────
	
	/** Directories (depth ≤ 3) containing a mod.manifest; the staging root itself counts. */
	static List<Path> findModRoots(Path staging) throws IOException {
		var found = new ArrayList<Path>();
		try (var walk = Files.walk(staging, 4)) {
			walk.filter(p -> p.getFileName() != null && p.getFileName().toString().equalsIgnoreCase(MANIFEST) && Files.isRegularFile(p))
					.map(Path::getParent).sorted(Comparator.comparingInt(Path::getNameCount)).forEach(found::add);
		}
		// drop roots nested inside an already accepted root
		var roots = new ArrayList<Path>();
		for (Path p : found) if (roots.stream().noneMatch(p::startsWith)) roots.add(p);
		return roots;
	}
	
	private static List<String> place(Path staging, Path modsDir, String archiveStem) throws IOException {
		var roots = findModRoots(staging);
		if (roots.isEmpty())
			throw new IOException("No " + MANIFEST + " found in the archive – this does not look like a KCD2 mod.");
		var installed = new ArrayList<String>();
		for (Path root : roots) {
			String folder;
			if (root.equals(staging)) {
				String id = readModId(root.resolve(MANIFEST));
				folder = safeName(id != null && ! id.isBlank() ? id : archiveStem);
			} else {
				folder = safeName(root.getFileName().toString());
			}
			copyTree(root, modsDir.resolve(folder));
			installed.add(folder);
		}
		return installed;
	}
	
	static String readModId(Path manifest) {
		try {
			var f = DocumentBuilderFactory.newInstance();
			f.setFeature("http://apache.org/xml/features/disallow-doctype-decl", true);
			f.setXIncludeAware(false);
			var doc = f.newDocumentBuilder().parse(manifest.toFile());
			var nl = doc.getElementsByTagName("modid");
			return nl.getLength() == 0 ? null : nl.item(0).getTextContent().trim();
		} catch (Exception e) {
			return null;
		}
	}
	
	static String stem(String fileName) {
		String n = fileName;
		String low = n.toLowerCase(Locale.ROOT);
		for (String ext : new String[]{".tar.gz", ".tgz", ".tar", ".zip", ".7z", ".rar", ".gz"})
			if (low.endsWith(ext)) return n.substring(0, n.length() - ext.length());
		return n;
	}
	
	static String safeName(String s) {
		String r = s.replaceAll("[\\\\/:*?\"<>|\\p{Cntrl}]", "_").trim();
		while (r.startsWith(".")) r = r.substring(1);
		return r.isEmpty() ? "mod" : r;
	}
	
	private static void copyTree(Path from, Path to) throws IOException {
		try (var walk = Files.walk(from)) {
			for (Path p : (Iterable<Path>) walk::iterator) {
				Path dest = to.resolve(from.relativize(p).toString());
				if (Files.isDirectory(p)) Files.createDirectories(dest);
				else { Files.createDirectories(dest.getParent()); Files.copy(p, dest, StandardCopyOption.REPLACE_EXISTING); }
			}
		}
	}
	
	static void deleteTree(Path p) {
		try (var walk = Files.walk(p)) {
			walk.sorted(Comparator.reverseOrder()).forEach(x -> { try { Files.deleteIfExists(x); } catch (IOException ignored) {} });
		} catch (IOException ignored) {}
	}
}
