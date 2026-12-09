package com.nukuhack.modforge.backend.mods;

import java.security.SecureRandom;
import java.util.regex.Pattern;

/**
 * KCD2 mod-id rules. The game only accepts lowercase letters and underscores (no digits, spaces or other
 * characters); an invalid id logs a warning and stops the mod from being loaded when {@code mod_order.txt}
 * exists. The folder name should equal the id.
 */
public final class ModIds {
	private static final Pattern VALID = Pattern.compile("^[a-z][a-z_]{0,63}$");
	private static final SecureRandom RNG = new SecureRandom();
	
	private ModIds() {}
	
	public static boolean isValid(String id) {
		return id != null && VALID.matcher(id).matches();
	}
	
	/** Turns any text into a valid id ("My Mod 2!" → "my_mod"); never returns an invalid id. */
	public static String slugify(String text) {
		String s = text == null ? "" : text.trim().toLowerCase(java.util.Locale.ROOT)
				.replaceAll("[^a-z]+", "_").replaceAll("_+", "_").replaceAll("^_|_$", "");
		if (s.length() > 64) s = s.substring(0, 64).replaceAll("_$", "");
		return s.isEmpty() ? "my_mod" : s;
	}
	
	/** A fresh unique-looking valid id such as {@code new_mod_qkzrwtxa} (letters only – no digits!). */
	public static String generate(String prefix, int letters) {
		var sb = new StringBuilder(slugify(prefix)).append('_');
		for (int i = 0; i < letters; i++) sb.append((char) ('a' + RNG.nextInt(26)));
		return sb.toString();
	}
	
	/** Ids from the list that the game would reject (for the load-order warning). */
	public static java.util.List<String> invalid(java.util.Collection<String> ids) {
		return ids.stream().filter(i -> ! isValid(i)).toList();
	}
}
