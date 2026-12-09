package com.nukuhack.modforge.backend.mods;

import java.io.IOException;
import java.nio.file.*;
import java.time.LocalDateTime;
import java.time.format.DateTimeFormatter;
import java.util.*;
import java.util.stream.Stream;

/**
 * Recoverable mod deletion: a mod folder is <i>moved</i> into a Trash folder (with a timestamp) instead of being
 * erased. Only direct children of the Mods folder that are real directories (no symlinks/junctions) are accepted.
 */
public final class ModTrash {
	private static final DateTimeFormatter STAMP = DateTimeFormatter.ofPattern("yyyyMMdd-HHmmss");
	
	private ModTrash() {}
	
	public static Path moveToTrash(Path modsRoot, Path modDir, Path trashRoot) throws IOException {
		Path root = modsRoot.toRealPath();
		if (Files.isSymbolicLink(modDir) || ! Files.isDirectory(modDir, LinkOption.NOFOLLOW_LINKS))
			throw new IOException("Refusing to delete: not a plain mod folder: " + modDir);
		Path real = modDir.toRealPath();
		if (! root.equals(real.getParent()))
			throw new IOException("Refusing to delete: " + modDir + " is not directly inside " + modsRoot);
		Files.createDirectories(trashRoot);
		String base = real.getFileName() + "_" + LocalDateTime.now().format(STAMP);
		Path target = trashRoot.resolve(base);
		for (int i = 2; Files.exists(target); i++) target = trashRoot.resolve(base + "-" + i);
		try {
			Files.move(real, target, StandardCopyOption.ATOMIC_MOVE);
		} catch (AtomicMoveNotSupportedException | DirectoryNotEmptyException e) {
			copyTree(real, target);       // different drive: copy first, delete the original only afterwards
			ArchiveInstaller.deleteTree(real);
		}
		return target;
	}
	
	/** Trash entries, newest first. */
	public static List<Path> list(Path trashRoot) throws IOException {
		if (! Files.isDirectory(trashRoot)) return List.of();
		try (Stream<Path> s = Files.list(trashRoot)) {
			return s.filter(Files::isDirectory).sorted(Comparator.comparing((Path p) -> p.getFileName().toString()).reversed()).toList();
		}
	}
	
	/** Original folder name of a trash entry ({@code my_mod_20260101-120000} → {@code my_mod}). */
	public static String originalName(Path trashEntry) {
		return trashEntry.getFileName().toString().replaceFirst("_\\d{8}-\\d{6}(-\\d+)?$", "");
	}
	
	public static Path restore(Path trashEntry, Path modsRoot) throws IOException {
		Path target = modsRoot.resolve(originalName(trashEntry));
		if (Files.exists(target)) throw new IOException("A mod folder named '" + target.getFileName() + "' already exists.");
		Files.createDirectories(modsRoot);
		try {
			Files.move(trashEntry, target, StandardCopyOption.ATOMIC_MOVE);
		} catch (AtomicMoveNotSupportedException | DirectoryNotEmptyException e) {
			copyTree(trashEntry, target);
			ArchiveInstaller.deleteTree(trashEntry);
		}
		return target;
	}
	
	private static void copyTree(Path from, Path to) throws IOException {
		try (Stream<Path> walk = Files.walk(from)) {
			for (Path p : (Iterable<Path>) walk::iterator) {
				Path dest = to.resolve(from.relativize(p).toString());
				if (Files.isDirectory(p)) Files.createDirectories(dest);
				else Files.copy(p, dest, StandardCopyOption.COPY_ATTRIBUTES);
			}
		}
	}
}
