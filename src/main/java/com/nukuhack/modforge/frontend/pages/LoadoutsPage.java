package com.nukuhack.modforge.frontend.pages;

import com.nukuhack.modforge.Util;
import com.nukuhack.modforge.backend.ModData;
import com.nukuhack.modforge.backend.mods.Loadouts;
import com.nukuhack.modforge.backend.model.Attribute;
import com.nukuhack.modforge.backend.service.ModService;
import com.nukuhack.modforge.frontend.BarManager;
import com.nukuhack.modforge.frontend.MainWindow;
import com.nukuhack.modforge.frontend.Page;
import lombok.extern.slf4j.Slf4j;

import javax.swing.*;
import java.awt.*;
import java.io.IOException;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.stream.Collectors;

/**
 * Mod loadouts: pick which mods (and in which order) are active for each of five save files, then write the
 * game's {@code Mods/mod_order.txt}. Also previews the summed buff parameters of the selected mods.
 */
@Slf4j
public class LoadoutsPage extends BasePage {
	
	private final Path file = Util.getConfigDir().resolve("loadouts.properties");
	private Loadouts loadouts = Loadouts.load(file);
	
	private final JComboBox<String> slotBox = new JComboBox<>(Loadouts.SLOTS.toArray(new String[0]));
	private final DefaultListModel<ModData> availModel = new DefaultListModel<>();
	private final DefaultListModel<ModData> slotModel = new DefaultListModel<>();
	private final JList<ModData> availList = new JList<>(availModel);
	private final JList<ModData> slotList = new JList<>(slotModel);
	private final JTextArea buffArea = new JTextArea();
	
	public LoadoutsPage(MainWindow w) {
		super(w);
		setBorder(BorderFactory.createEmptyBorder(24, 24, 24, 24));
		setLayout(new BorderLayout(0, 16));
		
		JPanel top = new JPanel(new BorderLayout());
		top.setOpaque(false);
		top.add(header("ui_loadouts"), BorderLayout.WEST);
		JPanel actions = new JPanel(new FlowLayout(FlowLayout.RIGHT, 8, 0));
		actions.setOpaque(false);
		styleCombo(slotBox);
		slotBox.addActionListener(e -> showSlot());
		actions.add(slotBox);
		actions.add(primaryBtn("ui_loadout_save", e -> save()));
		actions.add(primaryBtn("ui_loadout_apply", e -> apply()));
		actions.add(primaryBtn("ui_loadout_clear", e -> {
			loadouts.clear(slot());
			showSlot();
		}));
		top.add(actions, BorderLayout.EAST);
		add(top, BorderLayout.NORTH);
		
		for (var l : List.of(availList, slotList)) {
			l.setBackground(MainWindow.SURFACE);
			l.setForeground(MainWindow.TEXT);
			l.setFont(new Font("Roboto", Font.PLAIN, 13));
		}
		availList.addMouseListener(doubleClick(this::addSelected));
		slotList.addMouseListener(doubleClick(this::removeSelected));
		
		JPanel middle = new JPanel(new GridLayout(1, 3, 12, 0));
		middle.setOpaque(false);
		JPanel left = card("ui_loadout_available");
		left.add(new JScrollPane(availList), BorderLayout.CENTER);
		JPanel buttons = new JPanel(new GridLayout(4, 1, 0, 8));
		buttons.setOpaque(false);
		buttons.add(primaryBtn("ui_loadout_add", e -> addSelected()));
		buttons.add(primaryBtn("ui_loadout_remove", e -> removeSelected()));
		buttons.add(primaryBtn("ui_loadout_up", e -> moveSelected(-1)));
		buttons.add(primaryBtn("ui_loadout_down", e -> moveSelected(1)));
		JPanel buttonWrap = new JPanel(new GridBagLayout());
		buttonWrap.setOpaque(false);
		buttonWrap.add(buttons);
		JPanel right = card("ui_loadout_active");
		right.add(new JScrollPane(slotList), BorderLayout.CENTER);
		middle.add(left);
		middle.add(buttonWrap);
		middle.add(right);
		
		buffArea.setEditable(false);
		buffArea.setBackground(MainWindow.SURFACE);
		buffArea.setForeground(MainWindow.TEXT);
		buffArea.setFont(new Font("Roboto", Font.PLAIN, 12));
		JPanel buffCard = card("ui_loadout_buffs");
		var buffScroll = new JScrollPane(buffArea);
		buffScroll.setPreferredSize(new Dimension(0, 140));
		buffCard.add(buffScroll, BorderLayout.CENTER);
		
		JPanel center = new JPanel(new BorderLayout(0, 12));
		center.setOpaque(false);
		center.add(middle, BorderLayout.CENTER);
		center.add(buffCard, BorderLayout.SOUTH);
		add(center, BorderLayout.CENTER);
	}
	
	@Override
	public void refresh(Page source, Object... input) {
		super.refresh(source, input);
		loadouts = Loadouts.load(file);
		showSlot();
	}
	
	private String slot() {
		return (String) slotBox.getSelectedItem();
	}
	
	private static java.awt.event.MouseAdapter doubleClick(Runnable r) {
		return new java.awt.event.MouseAdapter() {
			@Override
			public void mouseClicked(java.awt.event.MouseEvent e) {
				if (e.getClickCount() == 2)
					r.run();
			}
		};
	}
	
	private ModData byId(String id) {
		return ModService.modCollection.stream().filter(m -> m != null && id.equals(m.getId())).findFirst().orElse(null);
	}
	
	private void showSlot() {
		availModel.clear();
		slotModel.clear();
		var ids = loadouts.get(slot());
		for (String id : ids) {
			var m = byId(id);
			if (m != null)
				slotModel.addElement(m);
		}
		for (var m : ModService.modCollection)
			if (m != null && ! ids.contains(m.getId()))
				availModel.addElement(m);
		updateBuffs();
	}
	
	private void addSelected() {
		for (var m : availList.getSelectedValuesList())
			loadouts.add(slot(), m.getId());
		showSlot();
	}
	
	private void removeSelected() {
		for (var m : slotList.getSelectedValuesList())
			loadouts.remove(slot(), m.getId());
		showSlot();
	}
	
	private void moveSelected(int delta) {
		var m = slotList.getSelectedValue();
		if (m == null)
			return;
		if (loadouts.move(slot(), m.getId(), delta)) {
			showSlot();
			slotList.setSelectedIndex(loadouts.get(slot()).indexOf(m.getId()));
		}
	}
	
	private void save() {
		try {
			loadouts.save(file);
			window.snackbar.show("ui_loadout_saved", BarManager.Type.SUCCESS);
		} catch (IOException e) {
			log.warn("Cannot save loadouts: {}", e.getMessage());
			window.snackbar.show("ui_loadout_save_failed", BarManager.Type.ERROR, e.getMessage());
		}
	}
	
	private void apply() {
		var gameDir = window.getRegistry().userConfig.getGameDir();
		if (gameDir.isBlank()) {
			window.snackbar.show("ui_loadout_no_gamedir", BarManager.Type.WARNING);
			return;
		}
		var ids = new ArrayList<String>();
		for (int i = 0; i < slotModel.size(); i++)
			ids.add(slotModel.get(i).getId());
		if (ids.isEmpty()) {
			window.snackbar.show("ui_loadout_empty", BarManager.Type.WARNING, slot());
			return;
		}
		var bad = com.nukuhack.modforge.backend.mods.ModIds.invalid(ids);
		if (! bad.isEmpty())
			window.snackbar.show("ui_loadout_invalid_ids", BarManager.Type.WARNING, String.join(", ", bad));
		try {
			Loadouts.writeModOrder(Util.modFolder(gameDir), ids);
			window.snackbar.show("ui_loadout_applied", BarManager.Type.SUCCESS, slot());
		} catch (IOException e) {
			log.warn("Cannot write mod_order.txt: {}", e.getMessage());
			window.snackbar.show("ui_loadout_apply_failed", BarManager.Type.ERROR, e.getMessage());
		}
	}
	
	private void updateBuffs() {
		var params = new ArrayList<Loadouts.Param>();
		for (int i = 0; i < slotModel.size(); i++)
			for (var item : slotModel.get(i).getItems())
				for (var attr : item.getAttributes())
					if (attr instanceof Attribute.BuffParamListAttribute buffs)
						for (var bp : buffs.getValue())
							if (bp != null)
								params.add(new Loadouts.Param(bp.name() == null ? "?" : bp.name().getName(),
										bp.operation() == null ? "?" : bp.operation().getSymbol(), bp.value()));
		buffArea.setText(Loadouts.aggregate(params).stream()
				.map(p -> p.key() + " " + p.operation() + " " + p.value())
				.collect(Collectors.joining("\n")));
		buffArea.setCaretPosition(0);
	}
}
