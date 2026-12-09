package com.nukuhack.image;

import javax.imageio.ImageIO;
import java.awt.image.BufferedImage;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.util.Locale;

/**
 * Converts a user image (PNG/JPG/TIFF/… or DDS) into the DDS format KCD2 expects for its texture role,
 * choosing the role from the file-name suffix ({@link FormatProfile#detect}).
 * Decoding/encoding of DDS is done natively; common raster formats go through ImageIO.
 */
public final class TextureImporter {
	
	private TextureImporter() {}
	
	public static TextureImportResult importTexture(byte[] data, String filename) throws IOException {
		var detected = FormatProfile.detect(filename);
		return importTexture(data, filename, detected, detected != FormatProfile.UNKNOWN);
	}
	
	public static TextureImportResult importTexture(byte[] data, String filename, FormatProfile profile) throws IOException {
		return importTexture(data, filename, profile, false);
	}
	
	private static TextureImportResult importTexture(byte[] data, String filename, FormatProfile profile, boolean auto) throws IOException {
		var result = TextureImportResult.b().file(filename).profile(profile).profileAutoDetected(auto);
		result.message(auto ? "Profile auto-detected from filename: " + profile.displayName
				: "Profile not detected from filename — using: " + profile.displayName);
		if (! auto)
			result.actionRequired("If '" + profile.displayName + "' is wrong, re-import and choose the correct profile.");
		
		BufferedImage img;
		try {
			if (filename.toLowerCase(Locale.ROOT).endsWith(".dds")) {
				img = NativeTex.decodeDdsToImage(data);
				result.detectedSourceFormat("DDS");
			} else {
				img = ImageIO.read(new ByteArrayInputStream(data));
				result.detectedSourceFormat(extension(filename).toUpperCase(Locale.ROOT));
			}
		} catch (IOException e) {
			result.warning("Could not read '" + filename + "': " + e.getMessage());
			return result.actionRequired("The file is not a readable image or DDS. Re-export it and try again.");
		}
		if (img == null) {
			result.warning("Unsupported image format: " + filename);
			return result.actionRequired("Use PNG, JPG, TIFF, TGA or DDS.");
		}
		
		int w = img.getWidth(), h = img.getHeight();
		result.dimensions(w, h);
		if (! isPow2(w) || ! isPow2(h))
			result.warning("Size " + w + "×" + h + " is not a power of two; KCD2 may not load it correctly.");
		if (w < 4 || h < 4)
			result.warning("Texture is smaller than 4×4 pixels; block compression needs at least 4×4.");
		if (w > 8192 || h > 8192)
			result.warning("Texture exceeds 8192 px in one dimension.");
		
		var target = switch (profile.targetFormat) {
			case BC1 -> NativeTex.Target.BC1;
			case BC3 -> NativeTex.Target.BC3;
			case BC5 -> NativeTex.Target.BC5;
			case BC7 -> NativeTex.Target.BC7;
			case UNCOMPRESSED_RGBA -> NativeTex.Target.RGBA8;
		};
		if (w < 4 && target != NativeTex.Target.RGBA8)
		{
			result.warning("Too small for block compression.");
			return result.actionRequired("Use at least 4×4 pixels or an uncompressed profile.");
		}
		byte[] dds = NativeTex.encodeImageToDds(img, target, true);
		result.succeeded(dds, profile.targetFormat.description);
		result.message(profile.guidance);
		return result;
	}
	
	private static boolean isPow2(int v) { return v > 0 && (v & (v - 1)) == 0; }
	
	private static String extension(String n) {
		int d = n.lastIndexOf('.');
		return d < 0 ? "" : n.substring(d + 1);
	}
}
