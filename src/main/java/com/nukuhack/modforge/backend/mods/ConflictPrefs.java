package com.nukuhack.modforge.backend.mods;

import java.io.IOException;
import java.io.Reader;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/** Whitelist and options of the conflict checker. */
public final class ConflictPrefs {
	public final Set<String> whitelist = new TreeSet<>();
	/** look up Steam Workshop titles online (cached) */
	public boolean lookupWorkshopNames = true;
	
	public static ConflictPrefs load(Path file) {
		var p = new ConflictPrefs();
		if (! Files.isRegularFile(file)) return p;
		var props = new Properties();
		try (Reader r = Files.newBufferedReader(file, StandardCharsets.UTF_8)) { props.load(r); }
		catch (IOException | IllegalArgumentException e) { return p; }
		for (String s : props.getProperty("whitelist", "").split("\n")) if (! s.isBlank()) p.whitelist.add(s.trim());
		p.lookupWorkshopNames = Boolean.parseBoolean(props.getProperty("lookupWorkshopNames", "true"));
		return p;
	}
	
	public void save(Path file) throws IOException {
		var props = new Properties();
		props.setProperty("whitelist", String.join("\n", whitelist));
		props.setProperty("lookupWorkshopNames", Boolean.toString(lookupWorkshopNames));
		if (file.getParent() != null) Files.createDirectories(file.getParent());
		Path tmp = file.resolveSibling(file.getFileName() + ".tmp");
		try (Writer w = Files.newBufferedWriter(tmp, StandardCharsets.UTF_8)) { props.store(w, "ModForge conflict checker"); }
		Files.move(tmp, file, StandardCopyOption.REPLACE_EXISTING);
	}
}
