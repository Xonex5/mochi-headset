import QtQuick
import qs.island

// The control center's headset page: sidetone, automatic power-off, lights
// and voice prompts, those the headset has. The values are the last ones set
// here that worked, since most headsets can't say what theirs are.
Item {
    id: root

    property var payload: null
    readonly property var headsets: payload?.headsets ?? []

    function set(action, value, headset) {
        Daemon.command("headset", action, [`${value}`, headset]);
    }

    implicitHeight: headsets.length > 0 ? column.implicitHeight : Theme.tileHeight

    Text {
        anchors.centerIn: parent
        visible: root.headsets.length === 0
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.WordWrap
        text: "No headset with settings is on"
        color: Theme.muted
        font.pixelSize: Theme.textBody
        font.family: Theme.fontFamily
    }

    Column {
        id: column

        width: parent.width
        spacing: Theme.spaceHuge

        Repeater {
            // A number, so a new state updates the rows in place: a new
            // array would make them again and end a drag.
            model: root.headsets.length

            Column {
                id: entry

                required property int index
                readonly property var headset: root.headsets[index] ?? null
                readonly property string key: headset?.id ?? ""

                width: column.width
                spacing: Theme.spaceMedium

                PanelHeader {
                    width: parent.width
                    title: entry.headset?.name ?? ""
                    icon: "headset_mic"
                }

                SidetoneRow {
                    visible: entry.headset?.sidetone != null
                    width: parent.width
                    control: entry.headset?.sidetone ?? null
                    onPicked: level => root.set("sidetone", level, entry.key)
                }

                ChoiceRow {
                    visible: entry.headset?.auto_off != null
                    width: parent.width
                    title: "Turn off when unused"
                    control: entry.headset?.auto_off ?? null
                    // A number set with `mochi ipc` may not be among them.
                    describe: minutes => minutes === 0 ? "Never" : `${minutes} min`
                    options: [0, 5, 10, 15, 30, 60, 90].map(minutes => ({
                                "value": `${minutes}`,
                                "label": minutes === 0 ? "Never" : `${minutes} min`
                            }))
                    onPicked: value => root.set("auto-off", value, entry.key)
                }

                ChoiceRow {
                    visible: entry.headset?.lights != null
                    width: parent.width
                    title: "Lights"
                    control: entry.headset?.lights ?? null
                    onPicked: value => root.set("lights", value === "1" ? "on" : "off", entry.key)
                }

                ChoiceRow {
                    visible: entry.headset?.voice_prompts != null
                    width: parent.width
                    title: "Voice prompts"
                    control: entry.headset?.voice_prompts ?? null
                    onPicked: value => root.set("voice-prompts", value === "1" ? "on" : "off", entry.key)
                }
            }
        }
    }
}
