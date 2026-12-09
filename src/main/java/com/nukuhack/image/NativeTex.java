package com.nukuhack.image;

import java.awt.image.BufferedImage;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Locale;

/**
 * Bridge to the native texture library ({@code native/}, Rust, built on rusty_dds).
 * <p>
 * The library is looked up in this order:
 * <ol>
 *   <li>system property {@code modforge.tex.lib} (absolute path, handy for development)</li>
 *   <li>bundled resource {@code /natives/<os>-<arch>/<libname>} extracted to a temp file</li>
 * </ol>
 * All methods throw {@link IOException} on failure (never crash the JVM on bad input).
 */
public final class NativeTex {
	
	/** Must match {@code Target::from_id} in the Rust crate. */
	public enum Target { BC1, BC3, BC5, BC7, RGBA8 }
	
	private static volatile boolean loaded;
	
	private NativeTex() {}
	
	private static native String version();
	private static native byte[] decodeDds(byte[] dds) throws IOException;
	private static native byte[] encodeDds(byte[] rgba, int w, int h, int target, boolean mips) throws IOException;
	private static native String[] convertKcd(String input, String outDir, String outFile, int flags) throws IOException;
	
	public static synchronized void load() throws IOException {
		if (loaded)
			return;
		String override = System.getProperty("modforge.tex.lib");
		try {
			if (override != null && ! override.isBlank()) {
				System.load(Path.of(override).toAbsolutePath().toString());
			} else {
				System.load(extractBundled().toString());
			}
		} catch (UnsatisfiedLinkError e) {
			throw new IOException("Cannot load native texture library: " + e.getMessage(), e);
		}
		loaded = true;
	}
	
	public static String nativeVersion() throws IOException {
		load();
		return version();
	}
	
	static String platformDir() {
		String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
		String arch = System.getProperty("os.arch", "").toLowerCase(Locale.ROOT);
		String o = os.contains("win") ? "windows" : os.contains("mac") || os.contains("darwin") ? "macos" : "linux";
		String a = arch.equals("aarch64") || arch.equals("arm64") ? "aarch64" : "x86_64";
		return o + "-" + a;
	}
	
	static String libFileName() {
		String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
		if (os.contains("win")) return "modforge_tex.dll";
		if (os.contains("mac") || os.contains("darwin")) return "libmodforge_tex.dylib";
		return "libmodforge_tex.so";
	}
	
	private static Path extractBundled() throws IOException {
		String res = "/natives/" + platformDir() + "/" + libFileName();
		try (InputStream in = NativeTex.class.getResourceAsStream(res)) {
			if (in == null)
				throw new IOException("No bundled native texture library for " + platformDir()
						+ " (" + res + "). Build it with `cargo build --release` in native/ and pass -Dmodforge.tex.lib=<path>.");
			Path tmp = Files.createTempFile("modforge_tex", libFileName().substring(libFileName().lastIndexOf('.')));
			tmp.toFile().deleteOnExit();
			Files.copy(in, tmp, java.nio.file.StandardCopyOption.REPLACE_EXISTING);
			return tmp;
		}
	}
	
	// ── high-level API ─────────────────────────────────────────────────────
	
	/** Decode mip 0 of any supported DDS into an ARGB image. */
	public static BufferedImage decodeDdsToImage(byte[] dds) throws IOException {
		load();
		byte[] raw = decodeDds(dds);
		ByteBuffer bb = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN);
		int w = bb.getInt(), h = bb.getInt();
		var img = new BufferedImage(w, h, BufferedImage.TYPE_INT_ARGB);
		int[] argb = new int[w * h];
		for (int i = 0, p = 8; i < argb.length; i++, p += 4) {
			argb[i] = (raw[p + 3] & 0xFF) << 24 | (raw[p] & 0xFF) << 16 | (raw[p + 1] & 0xFF) << 8 | (raw[p + 2] & 0xFF);
		}
		img.setRGB(0, 0, w, h, argb, 0, w);
		return img;
	}
	
	public static byte[] encodeImageToDds(BufferedImage img, Target target, boolean mips) throws IOException {
		load();
		int w = img.getWidth(), h = img.getHeight();
		int[] argb = img.getRGB(0, 0, w, h, null, 0, w);
		byte[] rgba = new byte[w * h * 4];
		for (int i = 0, p = 0; i < argb.length; i++, p += 4) {
			int v = argb[i];
			rgba[p] = (byte) (v >> 16);
			rgba[p + 1] = (byte) (v >> 8);
			rgba[p + 2] = (byte) v;
			rgba[p + 3] = (byte) (v >>> 24);
		}
		return encodeDds(rgba, w, h, target.ordinal(), mips);
	}
	
	public static byte[] encodeBc7(BufferedImage img) throws IOException {
		return encodeImageToDds(img, Target.BC7, true);
	}
	
	/** Convert a KCD split texture; returns the files written. */
	public static String[] convertKcdTexture(Path input, Path outDir, Path outFile, boolean rawDds, boolean separateGloss, boolean deleteSources) throws IOException {
		load();
		int flags = (rawDds ? 1 : 0) | (separateGloss ? 2 : 0) | (deleteSources ? 4 : 0);
		return convertKcd(input.toString(), outDir == null ? null : outDir.toString(), outFile == null ? null : outFile.toString(), flags);
	}
}
