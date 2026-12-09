package com.nukuhack.modforge.backend.mods;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.*;

/** Settings-page validation ported from the original ModForge. */
public final class Validators {
	private Validators() {}
	
	/** @return localisation keys of what is missing; empty list = valid KCD2 install folder */
	public static List<String> gameDirProblems(String dir) {
		var problems = new ArrayList<String>();
		if (dir == null || dir.isBlank() || ! Files.isDirectory(Path.of(dir))) {
			problems.add("ui_gamedir_missing");
			return problems;
		}
		Path base = Path.of(dir);
		if (! Files.isDirectory(base.resolve("Data"))) problems.add("ui_gamedir_no_data");
		if (! Files.isDirectory(base.resolve("Localization"))) problems.add("ui_gamedir_no_localization");
		if (! Files.isRegularFile(base.resolve("Data").resolve("Tables.pak"))) problems.add("ui_gamedir_no_tables");
		return problems;
	}
	
	/** @return localisation key explaining why the author name is rejected, or empty if fine */
	public static Optional<String> authorNameProblem(String name) {
		if (name == null || name.isBlank()) return Optional.of("ui_name_empty");
		String n = name.trim().toLowerCase(Locale.ROOT);
		return switch (n) {
			case "henry" -> Optional.of("ui_name_henry");
			case "hans" -> Optional.of("ui_name_hans");
			case "hanush" -> Optional.of("ui_name_hanush");
			case "brabant" -> Optional.of("ui_name_brabant");
			case "divish" -> Optional.of("ui_name_divish");
			default -> n.contains("radzig") ? Optional.of("ui_name_radzig") : Optional.empty();
		};
	}
	
	/** A mod counts as "yours" when its manifest author equals the configured author name. */
	public static boolean isUserMod(String manifestAuthor, String userName) {
		return manifestAuthor != null && ! manifestAuthor.isEmpty() && manifestAuthor.equals(userName);
	}
}
