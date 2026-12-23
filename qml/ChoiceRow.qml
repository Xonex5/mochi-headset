import QtQuick
import qs.island

// One value out of a few, off or on by default. None is marked until one
// was set from Mochi.
Column {
    id: root

    property string title: ""
    // As SidetoneRow's.
    property var control: null
    property var options: [
        {
            "value": "0",
            "label": "Off"
        },
        {
            "value": "1",
            "label": "On"
        }
    ]
    property var describe: number => number === 0 ? "Off" : "On"
    readonly property var number: control?.wanted ?? control?.value ?? null
    signal picked(string value)

    spacing: Theme.spaceTiny

    ControlLabel {
        width: parent.width
        title: root.title
        error: root.control?.error ?? ""
        value: root.number === null ? "Not set" : root.describe(root.number)
    }

    Segmented {
        width: parent.width
        options: root.options
        current: root.number === null ? "" : `${root.number}`
        onPicked: value => root.picked(value)
    }
}
