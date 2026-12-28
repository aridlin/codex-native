"""Publish the fixture's files on its private X11 clipboard."""
import sys
import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib, Gtk

Gtk.init()
files = [Gio.File.new_for_path(path) for path in sys.argv[1:]]
clipboard = Gdk.Display.get_default().get_clipboard()
clipboard.set(Gdk.FileList.new_from_array(files))
print("ready", flush=True)
GLib.MainLoop().run()
