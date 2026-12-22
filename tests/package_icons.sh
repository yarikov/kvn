set -euo pipefail

source /dev/stdin <<< "$installer"
configure_sing_box_capabilities() { return 0; }
refresh_system_integrations() { return 0; }

templates=usr/share/kvn/icons
icons=usr/share/omarchy/icons
papercraft=$icons/papercraft/kvn.svg.tpl
arcade=$icons/arcade/kvn.svg.tpl
mkdir -p "$templates" usr/bin
touch "$templates"/{papercraft,arcade}.svg.tpl
post_install
[[ ! -e usr/share/omarchy ]]

mkdir -p "$icons/papercraft"
post_upgrade
[[ ! -L $papercraft && ! -L $arcade ]]

touch usr/bin/omarchy
chmod +x usr/bin/omarchy
post_install
[[ -L $papercraft && $papercraft -ef $templates/papercraft.svg.tpl ]]
[[ ! -e $icons/arcade ]]
mkdir "$icons/arcade"
post_upgrade
[[ -L $arcade && $arcade -ef $templates/arcade.svg.tpl ]]
rm "$templates"/{papercraft,arcade}.svg.tpl
post_remove
[[ ! -L $papercraft && ! -L $arcade ]]

touch "$templates"/{papercraft,arcade}.svg.tpl
touch "$papercraft"
ln -s custom.svg.tpl "$arcade"
post_upgrade
rm "$templates"/{papercraft,arcade}.svg.tpl
post_remove
[[ -f $papercraft && ! -L $papercraft ]]
[[ $(readlink "$arcade") == custom.svg.tpl ]]
