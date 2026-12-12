// SPDX-License-Identifier: MPL-2.0
#include "settings.h"
#include <gtk/gtk.h>
static GtkWidget *window, *launcher, *devices, *slots, *actions, *live, *status, *meters[8],
    *labels[8];
static char *deviceText, *actionText;
static int updating, capturing;
static void selected(GtkComboBox *box, gpointer kind) {
  if (!updating)
    command(GPOINTER_TO_INT(kind), gtk_combo_box_get_active(box));
}
static void clicked(GtkButton *b, gpointer kind) {
  int k = GPOINTER_TO_INT(kind);
  command(k, k == 2 ? gtk_combo_box_get_active(GTK_COMBO_BOX(actions)) : 0);
}
static gboolean closed(GtkWidget *w, GdkEvent *e, gpointer data) {
  gtk_widget_hide(w);
  command(7, 0);
  return TRUE;
}
static gboolean focus_out(GtkWidget *w, GdkEvent *e, gpointer data) {
  command(3, 0);
  command(9, 0);
  return FALSE;
}
static gboolean keyboard(GtkWidget *w, GdkEventKey *e, gpointer data) {
  // GTK's X11/Wayland hardware codes are XKB (evdev + 8).
  const char *n = e->hardware_keycode >= 8 ? physical_key(e->hardware_keycode - 8) : NULL;
  if (!n)
    switch (e->keyval) {
    case GDK_KEY_Return:
      n = "enter";
      break;
    case GDK_KEY_Escape:
      n = "escape";
      break;
    case GDK_KEY_space:
      n = "space";
      break;
    case GDK_KEY_Left:
      n = "left";
      break;
    case GDK_KEY_Right:
      n = "right";
      break;
    case GDK_KEY_Up:
      n = "up";
      break;
    case GDK_KEY_Down:
      n = "down";
      break;
    case GDK_KEY_BackSpace:
      n = "backspace";
      break;
    case GDK_KEY_Page_Up:
      n = "page_up";
      break;
    case GDK_KEY_Page_Down:
      n = "page_down";
      break;
    case GDK_KEY_Control_L:
    case GDK_KEY_Control_R:
      n = "ctrl";
      break;
    case GDK_KEY_Shift_L:
    case GDK_KEY_Shift_R:
      n = "shift";
      break;
    case GDK_KEY_Alt_L:
    case GDK_KEY_Alt_R:
      n = "alt";
      break;
    default:
      n = NULL;
    }
  if (n) {
    char lower[32];
    g_strlcpy(lower, n, sizeof lower);
    for (char *p = lower; *p; p++)
      *p = g_ascii_tolower(*p);
    key(lower, e->type == GDK_KEY_PRESS);
  }
  return capturing;
}
static GtkWidget *text(const char *s) {
  GtkWidget *w = gtk_label_new(s);
  gtk_label_set_xalign(GTK_LABEL(w), 0);
  gtk_label_set_line_wrap(GTK_LABEL(w), TRUE);
  return w;
}
static void show_clicked(GtkButton *b, gpointer data) {
  gtk_widget_show_all(window);
  gtk_window_present(GTK_WINDOW(window));
}
int cs_init(void) {
  if (window)
    return 1;
  if (!gtk_init_check(NULL, NULL))
    return 0;
  window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
  gtk_window_set_title(GTK_WINDOW(window), "CrySirror Settings — Input");
  gtk_window_set_default_size(GTK_WINDOW(window), 800, 680);
  g_signal_connect(window, "delete-event", G_CALLBACK(closed), NULL);
  g_signal_connect(window, "key-press-event", G_CALLBACK(keyboard), NULL);
  g_signal_connect(window, "key-release-event", G_CALLBACK(keyboard), NULL);
  g_signal_connect(window, "focus-out-event", G_CALLBACK(focus_out), NULL);
  GtkWidget *grid = gtk_grid_new();
  gtk_container_set_border_width(GTK_CONTAINER(grid), 20);
  gtk_grid_set_row_spacing(GTK_GRID(grid), 10);
  gtk_grid_set_column_spacing(GTK_GRID(grid), 16);
  gtk_container_add(GTK_CONTAINER(window), grid);
  devices = gtk_combo_box_text_new();
  slots = gtk_combo_box_text_new();
  actions = gtk_combo_box_text_new();
  gtk_widget_set_hexpand(devices, TRUE);
  gtk_widget_set_hexpand(actions, TRUE);
  gtk_grid_attach(GTK_GRID(grid), text("Input device"), 0, 0, 1, 1);
  gtk_grid_attach(GTK_GRID(grid), devices, 1, 0, 1, 1);
  gtk_grid_attach(GTK_GRID(grid), text("Profile slot"), 0, 1, 1, 1);
  gtk_grid_attach(GTK_GRID(grid), slots, 1, 1, 1, 1);
  for (int i = 0; i < 16; i++) {
    char b[32];
    snprintf(b, sizeof b, "Profile %d", i + 1);
    gtk_combo_box_text_append_text(GTK_COMBO_BOX_TEXT(slots), b);
  }
  gtk_combo_box_set_active(GTK_COMBO_BOX(slots), 0);
  g_signal_connect(devices, "changed", G_CALLBACK(selected), GINT_TO_POINTER(1));
  g_signal_connect(slots, "changed", G_CALLBACK(selected), GINT_TO_POINTER(8));
  gtk_grid_attach(GTK_GRID(grid),
                  text("Independent mappings; multiplayer player assignment is not supported. "
                       "Identical controllers may require profile selection after reconnecting."),
                  0, 2, 2, 1);
  live = text("");
  gtk_label_set_max_width_chars(GTK_LABEL(live), 100);
  gtk_grid_attach(GTK_GRID(grid), live, 0, 3, 2, 1);
  for (int i = 0; i < 8; i++) {
    labels[i] = text(axes[i]);
    meters[i] = gtk_level_bar_new_for_interval(0, (i == 4 || i == 5) ? 1 : 2);
    gtk_grid_attach(GTK_GRID(grid), labels[i], 0, 4 + i, 1, 1);
    gtk_grid_attach(GTK_GRID(grid), meters[i], 1, 4 + i, 1, 1);
    atk_object_set_name(gtk_widget_get_accessible(meters[i]), axes[i]);
  }
  gtk_grid_attach(GTK_GRID(grid), text("Output control"), 0, 12, 1, 1);
  gtk_grid_attach(GTK_GRID(grid), actions, 1, 12, 1, 1);
  status = text("");
  gtk_label_set_max_width_chars(GTK_LABEL(status), 100);
  gtk_grid_attach(GTK_GRID(grid), status, 0, 13, 2, 1);
  GtkWidget *row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
  const char *titles[] = {"Rebind…", "Cancel capture", "Restore defaults", "Swap conflict"};
  for (int i = 0; i < 4; i++) {
    GtkWidget *b = gtk_button_new_with_label(titles[i]);
    g_signal_connect(b, "clicked", G_CALLBACK(clicked), GINT_TO_POINTER(i + 2));
    gtk_box_pack_start(GTK_BOX(row), b, FALSE, FALSE, 0);
  }
  gtk_grid_attach(GTK_GRID(grid), row, 0, 14, 2, 1);
  // A persistent native host entry independent of the guest's menu tree.
  launcher = gtk_window_new(GTK_WINDOW_TOPLEVEL);
  gtk_window_set_title(GTK_WINDOW(launcher), "CrySirror Host");
  gtk_window_set_resizable(GTK_WINDOW(launcher), FALSE);
  GtkWidget *b = gtk_button_new_with_label("Settings…");
  gtk_container_set_border_width(GTK_CONTAINER(launcher), 12);
  gtk_container_add(GTK_CONTAINER(launcher), b);
  g_signal_connect(b, "clicked", G_CALLBACK(show_clicked), NULL);
  g_signal_connect(launcher, "delete-event", G_CALLBACK(gtk_true), NULL);
  gtk_widget_show_all(launcher);
  return 1;
}
void cs_show(void) {
  if (cs_init())
    show_clicked(NULL, NULL);
}
int cs_visible(void) { return window && gtk_widget_get_visible(window); }
void cs_pump(void) {
  for (int i = 0; i < 64 && gtk_events_pending(); i++)
    gtk_main_iteration_do(FALSE);
}
void cs_standalone_pump(void) { cs_pump(); }
static void choices(GtkWidget *w, const char *s, char **last) {
  if (!*last || strcmp(*last, s)) {
    int selected = gtk_combo_box_get_active(GTK_COMBO_BOX(w));
    gtk_combo_box_text_remove_all(GTK_COMBO_BOX_TEXT(w));
    char **lines = g_strsplit(s, "\n", -1);
    int count = 0;
    for (; lines[count]; count++)
      gtk_combo_box_text_append_text(GTK_COMBO_BOX_TEXT(w), lines[count]);
    gtk_combo_box_set_active(GTK_COMBO_BOX(w), MAX(0, MIN(selected, count - 1)));
    g_strfreev(lines);
    g_free(*last);
    *last = g_strdup(s);
  }
}
void cs_update(const char *d, int selected, int slot, const char *a, const char *l, const char *s,
               const double *v, int capture) {
  if (!window)
    return;
  updating = 1;
  choices(devices, d, &deviceText);
  choices(actions, a, &actionText);
  gtk_combo_box_set_active(GTK_COMBO_BOX(devices), selected);
  gtk_combo_box_set_active(GTK_COMBO_BOX(slots), slot);
  gtk_widget_set_sensitive(slots, selected != 0);
  gtk_label_set_text(GTK_LABEL(live), l);
  gtk_label_set_text(GTK_LABEL(status), s);
  for (int i = 0; i < 8; i++) {
    char b[80];
    snprintf(b, sizeof b, "%s  %+.2f", axes[i], v[i]);
    gtk_label_set_text(GTK_LABEL(labels[i]), b);
    gtk_level_bar_set_value(GTK_LEVEL_BAR(meters[i]), (i == 4 || i == 5) ? v[i] : v[i] + 1);
  }
  capturing = capture;
  updating = 0;
}
void cs_destroy(void) {
  if (window)
    gtk_widget_destroy(window);
  if (launcher)
    gtk_widget_destroy(launcher);
  window = launcher = NULL;
  g_clear_pointer(&deviceText, g_free);
  g_clear_pointer(&actionText, g_free);
  qr = qw = 0;
}
