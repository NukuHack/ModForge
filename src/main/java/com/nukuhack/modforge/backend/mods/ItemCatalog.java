package com.nukuhack.modforge.backend.mods;

import org.w3c.dom.Element;
import org.w3c.dom.Node;

import javax.xml.parsers.DocumentBuilderFactory;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.*;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/**
 * The game's vanilla item data, read from the installed game: attribute schema per item type (from
 * {@code item.xsd}) plus every vanilla item, from which the value range of each numeric attribute is derived.
 * Used to validate mod items before they are exported.
 */
public final class ItemCatalog {
	
	public static final String TABLES_PAK = "Data/Tables.pak";
	static final String XSD = "libs/tables/item/item.xsd";
	static final String TABLE_PREFIX = "libs/tables/item/item";
	static final String XS = "http://www.w3.org/2001/XMLSchema";
	
	public static final class AttrSpec {
		public final String name;
		public String xsdType = "";
		public boolean required;
		/** null, "int" or "float" – set when every vanilla value is numeric */
		public String numeric;
		public Double lo, hi;
		private boolean allNumeric = true, allInt = true, seen;
		
		AttrSpec(String name) { this.name = name; }
		
		public boolean isBool() { return "boolean".equals(xsdType); }
		
		void observe(String v) {
			if (! allNumeric) return;
			try {
				double d = Double.parseDouble(v);
				if (Double.isNaN(d) || Double.isInfinite(d)) throw new NumberFormatException();
				if (v.contains(".") || v.toLowerCase(Locale.ROOT).contains("e")) allInt = false;
				lo = seen ? Math.min(lo, d) : d;
				hi = seen ? Math.max(hi, d) : d;
				seen = true;
			} catch (NumberFormatException e) {
				allNumeric = false;
			}
		}
		
		void finish() {
			if (isBool() || ! allNumeric || ! seen) { numeric = null; lo = hi = null; }
			else numeric = allInt ? "int" : "float";
		}
	}
	
	public static final class TypeSchema {
		public final String tag;
		public final Map<String, AttrSpec> attrs = new LinkedHashMap<>();
		public int count;
		TypeSchema(String tag) { this.tag = tag; }
		public List<String> required() { return attrs.values().stream().filter(a -> a.required).map(a -> a.name).toList(); }
	}
	
	public record VanillaItem(String guid, String tag, String name, Map<String, String> attrs, String source) {}
	
	private final Map<String, TypeSchema> schemas;
	private final Map<String, VanillaItem> byGuid = new HashMap<>();
	private final Map<String, VanillaItem> byName = new HashMap<>();
	
	private ItemCatalog(Map<String, TypeSchema> schemas, List<VanillaItem> items) {
		this.schemas = schemas;
		for (var i : items) {
			byGuid.putIfAbsent(i.guid(), i);
			byName.putIfAbsent(i.name().toLowerCase(Locale.ROOT), i);
		}
	}
	
	public TypeSchema schema(String tag) { return schemas.get(tag); }
	public VanillaItem item(String guid) { return guid == null ? null : byGuid.get(guid.toLowerCase(Locale.ROOT)); }
	public VanillaItem byName(String name) { return name == null ? null : byName.get(name.toLowerCase(Locale.ROOT)); }
	public int size() { return byGuid.size(); }
	public Set<String> types() { return schemas.keySet(); }
	
	public static ItemCatalog load(Path gameDir) throws IOException {
		Path pak = gameDir.resolve(TABLES_PAK);
		if (! Files.isRegularFile(pak))
			throw new IOException("Tables.pak not found in " + gameDir);
		try (var zip = new ZipFile(pak.toFile())) {
			return build(zip);
		}
	}
	
	static ItemCatalog build(ZipFile zip) throws IOException {
		ZipEntry xsd = null;
		var tables = new ArrayList<ZipEntry>();
		for (var e : Collections.list(zip.entries())) {
			String n = e.getName().replace('\\', '/').toLowerCase(Locale.ROOT);
			if (n.equals(XSD)) xsd = e;
			else if (n.startsWith(TABLE_PREFIX) && n.endsWith(".xml")) {
				String stem = n.substring(n.lastIndexOf('/') + 1, n.length() - 4);
				if (stem.equals("item") || stem.startsWith("item__")) tables.add(e);
			}
		}
		if (xsd == null) throw new IOException("item.xsd is missing from Tables.pak");
		tables.sort(Comparator.comparing(ZipEntry::getName));
		
		var schemas = new LinkedHashMap<String, TypeSchema>();
		try (InputStream in = zip.getInputStream(xsd)) { parseXsd(in, schemas); }
		
		var items = new ArrayList<VanillaItem>();
		for (var t : tables) {
			String stem = t.getName().substring(t.getName().replace('\\', '/').lastIndexOf('/') + 1);
			try (InputStream in = zip.getInputStream(t)) {
				var doc = parser().parse(in);
				var classes = firstChild(doc.getDocumentElement(), "ItemClasses");
				if (classes == null) continue;
				for (Node n = classes.getFirstChild(); n != null; n = n.getNextSibling()) {
					if (! (n instanceof Element row)) continue;
					String guid = row.getAttribute("Id").toLowerCase(Locale.ROOT);
					if (guid.isEmpty()) continue;
					var attrs = new LinkedHashMap<String, String>();
					var map = row.getAttributes();
					for (int i = 0; i < map.getLength(); i++) attrs.put(map.item(i).getNodeName(), map.item(i).getNodeValue());
					items.add(new VanillaItem(guid, row.getTagName(), row.getAttribute("Name"), attrs, stem));
				}
			} catch (org.xml.sax.SAXException | IOException ex) {
				// one broken table must not take the whole catalog down
			}
		}
		for (var item : items) {
			var schema = schemas.computeIfAbsent(item.tag(), TypeSchema::new);
			schema.count++;
			item.attrs().forEach((k, v) -> schema.attrs.computeIfAbsent(k, AttrSpec::new).observe(v));
		}
		schemas.values().forEach(s -> s.attrs.values().forEach(AttrSpec::finish));
		return new ItemCatalog(schemas, items);
	}
	
	private static void parseXsd(InputStream in, Map<String, TypeSchema> out) throws IOException {
		try {
			var root = parser().parse(in).getDocumentElement();
			for (Node n = root.getFirstChild(); n != null; n = n.getNextSibling()) {
				if (! (n instanceof Element el) || ! isXs(el, "element")) continue;
				String tag = el.getAttribute("name");
				if (tag.isEmpty() || tag.equals("database") || tag.equals("ItemClasses")) continue;
				Element complex = null;
				for (Node c = el.getFirstChild(); c != null; c = c.getNextSibling())
					if (c instanceof Element ce && isXs(ce, "complexType")) complex = ce;
				if (complex == null) continue;
				var schema = new TypeSchema(tag);
				for (Node c = complex.getFirstChild(); c != null; c = c.getNextSibling()) {
					if (! (c instanceof Element ae) || ! isXs(ae, "attribute")) continue;
					String name = ae.getAttribute("name");
					if (name.isEmpty()) continue;
					var spec = new AttrSpec(name);
					spec.xsdType = ae.getAttribute("type").replace("xs:", "");
					spec.required = "required".equals(ae.getAttribute("use"));
					schema.attrs.put(name, spec);
				}
				if (! schema.attrs.isEmpty()) out.put(tag, schema);
			}
		} catch (org.xml.sax.SAXException e) {
			throw new IOException("item.xsd is not readable: " + e.getMessage(), e);
		}
	}
	
	private static boolean isXs(Element e, String local) {
		return local.equals(e.getLocalName()) && XS.equals(e.getNamespaceURI());
	}
	
	private static Element firstChild(Element parent, String tag) {
		for (Node n = parent.getFirstChild(); n != null; n = n.getNextSibling())
			if (n instanceof Element e && e.getTagName().equals(tag)) return e;
		return null;
	}
	
	private static javax.xml.parsers.DocumentBuilder parser() {
		try {
			var f = DocumentBuilderFactory.newInstance();
			f.setNamespaceAware(true);
			f.setFeature("http://apache.org/xml/features/disallow-doctype-decl", true);
			f.setXIncludeAware(false);
			var b = f.newDocumentBuilder();
			b.setErrorHandler(null); // no console noise for unreadable tables; errors surface as exceptions
			return b;
		} catch (Exception e) {
			throw new IllegalStateException(e);
		}
	}
}
