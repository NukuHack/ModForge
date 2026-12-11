package com.nukuhack.modforge.backend.mods;

import java.io.IOException;
import java.nio.file.*;
import java.time.LocalDateTime;
import java.time.format.DateTimeFormatter;
import java.util.*;
import java.util.stream.Stream;

/**
 * Safety net for exporting: before a mod's {@code .pak} files and manifest are overwritten, the current ones are
 * copied to {@code <backupRoot>/<modId>/<timestamp>/}. Only the newest {@code keep} backups are retained.
 */
public final class ExportBackup {
	private static final DateTimeFormatter STAMP = DateTimeFormatter.ofPattern("yyyyMMdd-HHmmss-SSS");
	
	private ExportBackup() {}
	
	/** @return the backup folder, or empty when there was nothing to back up */
	public static Optional<Path> backup(Path modDir, Path backupRoot, String modId, int keep) throws IOException {
		if (! Files.isDirectory(modDir)) return Optional.empty();
		var files = new ArrayList<Path>();
		try (Stream<Path> s = Files.walk(modDir)) {
			s.filter(Files::isRegularFile).filter(p -> {
				Path rel = modDir.relativize(p);
				if (rel.toString().contains("_stage")) return false;
				String n = p.getFileName().toString().toLowerCase(Locale.ROOT);
				return n.endsWith(".pak") || n.equals("mod.manifest") || n.equals("mod.cfg");
			}).forEach(files::add);
		}
		if (files.isEmpty()) return Optional.empty();
		Path dir = backupRoot.resolve(safe(modId));
		Files.createDirectories(dir);
		// Names are fixed-width timestamps, so sorting by name == sorting by time. A new backup must always sort
		// after every existing one (even within the same millisecond, or after pruning freed an older name).
		String newest = list(backupRoot, modId).stream().findFirst().map(p -> p.getFileName().toString()).orElse("");
		LocalDateTime now = LocalDateTime.now();
		String name = now.format(STAMP);
		while (name.compareTo(newest) <= 0) {
			now = now.plusNanos(1_000_000);
			name = now.format(STAMP);
		}
		Path target = dir.resolve(name);
		for (Path f : files) {
			Path dest = target.resolve(modDir.relativize(f).toString());
			Files.createDirectories(dest.getParent());
			Files.copy(f, dest, StandardCopyOption.COPY_ATTRIBUTES);
		}
		prune(dir, keep);
		return Optional.of(target);
	}
	
	/** Backups of a mod, newest first. */
	public static List<Path> list(Path backupRoot, String modId) throws IOException {
		Path dir = backupRoot.resolve(safe(modId));
		if (! Files.isDirectory(dir)) return List.of();
		try (Stream<Path> s = Files.list(dir)) {
			return s.filter(Files::isDirectory).sorted(Comparator.comparing((Path p) -> p.getFileName().toString()).reversed()).toList();
		}
	}
	
	private static void prune(Path modBackups, int keep) throws IOException {
		List<Path> all;
		try (Stream<Path> s = Files.list(modBackups)) {
			all = s.filter(Files::isDirectory).sorted(Comparator.comparing((Path p) -> p.getFileName().toString()).reversed()).toList();
		}
		for (int i = Math.max(1, keep); i < all.size(); i++) ArchiveInstaller.deleteTree(all.get(i));
	}
	
	private static String safe(String id) { return id.replaceAll("[^A-Za-z0-9_.-]", "_"); }
}
