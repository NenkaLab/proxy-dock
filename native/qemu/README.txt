QEMU for RouteDock's Direct line (Windows)

RouteDock starts this program to run the small virtual machine of a Direct line where Hyper-V does not work.

qemu-system-x86_64.exe is QEMU (https://www.qemu.org), under the GNU General Public License, version 2, built without
changes to its source and with only the parts that virtual machine needs. It contains GLib and proxy-libintl (GNU
Lesser General Public License), libslirp, PCRE2, libffi and zlib (BSD and similar licenses), and the runtime of GCC and
mingw-w64. share/ holds the firmware QEMU starts: SeaBIOS (GNU Lesser General Public License, version 3) and two small
programs of QEMU's own. The license texts are in licenses/.

Source: routedock-qemu-source.zip, on the same release page as this file
(https://github.com/NenkaLab/route-dock/releases), has the complete source of all of it, as its projects published it,
and the script that builds this program. RouteDock itself is a separate program, under the GPL v3.

These programs come with ABSOLUTELY NO WARRANTY.
