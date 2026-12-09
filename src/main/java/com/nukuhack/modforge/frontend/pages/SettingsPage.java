package com.nukuhack.modforge.frontend.pages;

import com.nukuhack.modforge.Singleton;
import com.nukuhack.modforge.Util;
import com.nukuhack.modforge.backend.model.E.Language;
import com.nukuhack.modforge.backend.service.UserConfig;
import com.nukuhack.modforge.backend.mods.Validators;
import com.nukuhack.modforge.frontend.BarManager;
import com.nukuhack.modforge.frontend.MainWindow;
import com.nukuhack.modforge.frontend.Page;
import lombok.extern.slf4j.Slf4j;

import javax.swing.*;
import java.awt.*;

import static com.nukuhack.modforge.frontend.MainWindow.getLocalText;

@Slf4j
public class SettingsPage extends BasePage {
	
	private final JTextField gameDir = styledField("e.g. C:/SteamLibrary/…/KingdomComeDeliverance2");
	private final JPanel card = card(null);
	private final JTextField nexusDir = styledField("ui_nexus_dir_placeholder");
	private final JTextField userName = styledField("ui_username_placeholder");
	private final JComboBox<String> langBox = new JComboBox<>(Language.getAllLang());
	private final JCheckBox loadGameData = new JCheckBox();
	private final UserConfig userConfig;
	
	public SettingsPage(MainWindow w) {
		super(w);
		userConfig = w.getRegistry().userConfig;
		setBorder(BorderFactory.createEmptyBorder(24, 24, 24, 24));
		add(header("ui_settings"), BorderLayout.NORTH);
		
		card.setLayout(new GridBagLayout());
		
		JPanel cardWithComponents = createSettingsCard(w);
		add(cardWithComponents, BorderLayout.CENTER);
	}
	
	@Override
	public void refresh(Page source, Object... input) {
		super.refresh(source, input);
		fill(gameDir, userConfig.getGameDir());
		fill(userName, userConfig.getUserName());
		fill(nexusDir, userConfig.getNexusModsDir());
		langBox.setSelectedItem(userConfig.getLanguage().getDisplayName());
		loadGameData.setSelected(userConfig.isAutoLoadGameData());
	}
	
	private static void fill(JTextField f, String value) {
		if (value != null && ! value.isBlank()) {
			f.setForeground(MainWindow.TEXT);
			f.setText(value);
		}
	}
	
	private static JLabel label(String text) {
		JLabel l = new JLabel(getLocalText(text));
		l.setForeground(MainWindow.TEXT);
		l.setFont(new Font("Roboto", Font.PLAIN, 13));
		return l;
	}
	
	private JPanel createSettingsCard(MainWindow w) {
		GridBagConstraints gc = new GridBagConstraints();
		gc.insets = new Insets(8, 6, 8, 6);
		gc.fill = GridBagConstraints.HORIZONTAL;
		
		gc.gridwidth = 1;
		gc.gridy = 1;
		
		gc.gridx = 0;
		gc.weightx = 0.15;
		card.add(label("ui_game_directory"), gc);
		gc.gridx = 1;
		gc.weightx = 0.75;
		gameDir.setForeground(MainWindow.TEXT);
		card.add(gameDir, gc);
		gc.gridx = 2;
		gc.weightx = 0.1;
		card.add(primaryBtn("ui_browse", e -> Util.pickFolderAsync().thenAccept(path -> {
			if (path != null) {
				var problems = Validators.gameDirProblems(path);
				if (! problems.isEmpty()) {
					w.snackbar.show("ui_gamedir_invalid", BarManager.Type.ERROR, getLocalText(problems.get(0)));
					return;
				}
				gameDir.setText(path);
				gameDir.setForeground(MainWindow.TEXT);
				w.snackbar.show("ui_gamedir_set", BarManager.Type.SUCCESS);
			}
		})), gc);
		
		gc.gridx = 0;
		gc.gridy = 2;
		gc.weightx = 0.15;
		card.add(label("ui_author_name"), gc);
		gc.gridx = 1;
		gc.weightx = 0.85;
		gc.gridwidth = 2;
		userName.setForeground(MainWindow.TEXT);
		card.add(userName, gc);
		
		gc.gridx = 0;
		gc.gridy = 3;
		gc.weightx = 0.15;
		gc.gridwidth = 1;
		card.add(label("ui_language"), gc);
		gc.gridx = 1;
		gc.weightx = 0.85;
		gc.gridwidth = 2;
		langBox.setBackground(new Color(0x313244));
		langBox.setForeground(MainWindow.TEXT);
		langBox.setFont(new Font("Roboto", Font.PLAIN, 13));
		card.add(langBox, gc);
		
		gc.gridx = 0;
		gc.gridy = 4;
		gc.gridwidth = 1;
		gc.weightx = 0.15;
		card.add(label("ui_load_game_data_startup"), gc);
		gc.gridx = 1;
		gc.gridwidth = 1;
		card.add(loadGameData, gc);
		
		gc.gridx = 0;
		gc.gridy = 5;
		gc.weightx = 0.15;
		gc.gridwidth = 1;
		card.add(label("ui_nexus_dir"), gc);
		gc.gridx = 1;
		gc.weightx = 0.75;
		nexusDir.setForeground(MainWindow.TEXT);
		card.add(nexusDir, gc);
		gc.gridx = 2;
		gc.weightx = 0.1;
		card.add(primaryBtn("ui_browse", e -> Util.pickFolderAsync().thenAccept(path -> {
			if (path != null) {
				nexusDir.setText(path);
				nexusDir.setForeground(MainWindow.TEXT);
			}
		})), gc);
		
		gc.gridx = 1;
		gc.gridy = 6;
		gc.weightx = 0;
		gc.gridwidth = 1;
		card.add(primaryBtn("ui_settings_save", e -> {
			var nameProblem = Validators.authorNameProblem(userName.getText());
			if (nameProblem.isPresent()) {
				w.snackbar.show(nameProblem.get(), BarManager.Type.ERROR);
				return;
			}
			var dirText = gameDir.getText().trim();
			if (! dirText.isEmpty() && ! dirText.equals(getLocalText("e.g. C:/SteamLibrary/…/KingdomComeDeliverance2"))) {
				var dirProblems = Validators.gameDirProblems(dirText);
				if (! dirProblems.isEmpty()) {
					w.snackbar.show("ui_gamedir_invalid", BarManager.Type.ERROR, getLocalText(dirProblems.get(0)));
					return;
				}
			}
			userConfig.setNexusModsDir(nexusDir.getText().trim().equals(getLocalText("ui_nexus_dir_placeholder")) ? "" : nexusDir.getText().trim());
			userConfig.setGameDir(gameDir.getText());
			userConfig.setUserName(userName.getText());
			var sel = (String) langBox.getSelectedItem();
			if (sel != null)
				userConfig.setLanguage(Language.fromDisplayName(sel));
			userConfig.setAutoLoadGameData(loadGameData.isSelected());
			executor.submit(() -> {
				userConfig.save();
				SwingUtilities.invokeLater(() -> w.snackbar.show("ui_settings_saved", BarManager.Type.SUCCESS));
			});
		}), gc);
		gc.gridx = 2;
		gc.gridy = 6;
		gc.weightx = 0;
		gc.gridwidth = 1;
		card.add(primaryBtn("ui_refresh_all", e -> executor.submit(() -> {
			Singleton.getRegistry().init();
			SwingUtilities.invokeLater(() -> w.snackbar.show("ui_refresh_success", BarManager.Type.SUCCESS));
		})), gc);
		
		return card;
	}
}

