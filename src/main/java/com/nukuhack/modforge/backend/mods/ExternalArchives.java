package com.nukuhack.modforge.backend.mods;

import com.github.junrar.Archive;
import com.github.junrar.rarfile.FileHeader;
import org.apache.commons.compress.archivers.sevenz.SevenZArchiveEntry;
import org.apache.commons.compress.archivers.sevenz.SevenZFile;

import java.io.*;
import java.nio.file.Path;

/**
 * 7z and RAR support through commons-compress and junrar. Kept in its own class so the rest of the installer
 * works even if these optional libraries are missing from the classpath.
 */
final class ExternalArchives {
	private ExternalArchives() {}
	
	@SuppressWarnings("deprecation")
	static void sevenZip(Path archive, ArchiveInstaller.Sink sink) throws IOException {
		try (var f = new SevenZFile(archive.toFile())) {
			SevenZArchiveEntry e;
			while ((e = f.getNextEntry()) != null) {
				if (e.isDirectory()) { sink.accept(e.getName(), true, null); continue; }
				sink.accept(e.getName(), false, new InputStream() {
					@Override public int read() throws IOException { return f.read(); }
					@Override public int read(byte[] b, int off, int len) throws IOException { return f.read(b, off, len); }
				});
			}
		} catch (NoClassDefFoundError err) {
			throw new IOException("7z support library (commons-compress) is missing", err);
		}
	}
	
	static void rar(Path archive, ArchiveInstaller.Sink sink) throws IOException {
		try (var a = new Archive(archive.toFile())) {
			FileHeader fh;
			while ((fh = a.nextFileHeader()) != null) {
				if (fh.isDirectory()) { sink.accept(fh.getFileName(), true, null); continue; }
				var buf = new ByteArrayOutputStream();
				a.extractFile(fh, buf);
				sink.accept(fh.getFileName(), false, new ByteArrayInputStream(buf.toByteArray()));
			}
		} catch (NoClassDefFoundError err) {
			throw new IOException("RAR support library (junrar) is missing", err);
		} catch (com.github.junrar.exception.RarException e) {
			throw new IOException("Cannot read RAR archive: " + e.getMessage(), e);
		}
	}
}
