package com.nukuhack.image;

import java.io.IOException;
import java.io.Reader;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.Properties;

/** Remembered paths/options of the texture converter page (the original exporter's "remember paths"). */
public final class KcdPrefs {
	public String input = "";
	public String output = "";
	public boolean saveRaw, separateGloss, deleteSource, recursive;
	/** When false, paths are not restored (and not stored); option checkboxes always are. */
	public boolean rememberPaths = true;
	
	public static KcdPrefs load(Path file) {
		var k = new KcdPrefs();
		if (! Files.isRegularFile(file)) return k;
		var p = new Properties();
		try (Reader r = Files.newBufferedReader(file, StandardCharsets.UTF_8)) {
			p.load(r);
		} catch (IOException | IllegalArgumentException e) {
			return k;
		}
		k.rememberPaths = Boolean.parseBoolean(p.getProperty("rememberPaths", "true"));
		if (k.rememberPaths) {
			k.input = p.getProperty("input", "");
			k.output = p.getProperty("output", "");
		}
		k.saveRaw = Boolean.parseBoolean(p.getProperty("saveRaw", "false"));
		k.separateGloss = Boolean.parseBoolean(p.getProperty("separateGloss", "false"));
		k.deleteSource = Boolean.parseBoolean(p.getProperty("deleteSource", "false"));
		k.recursive = Boolean.parseBoolean(p.getProperty("recursive", "false"));
		return k;
	}
	
	public void save(Path file) throws IOException {
		var p = new Properties();
		p.setProperty("rememberPaths", Boolean.toString(rememberPaths));
		if (rememberPaths) {
			p.setProperty("input", input);
			p.setProperty("output", output);
		}
		p.setProperty("saveRaw", Boolean.toString(saveRaw));
		p.setProperty("separateGloss", Boolean.toString(separateGloss));
		p.setProperty("deleteSource", Boolean.toString(deleteSource));
		p.setProperty("recursive", Boolean.toString(recursive));
		if (file.getParent() != null) Files.createDirectories(file.getParent());
		Path tmp = file.resolveSibling(file.getFileName() + ".tmp");
		try (Writer w = Files.newBufferedWriter(tmp, StandardCharsets.UTF_8)) {
			p.store(w, "ModForge texture converter");
		}
		Files.move(tmp, file, StandardCopyOption.REPLACE_EXISTING);
	}
}
