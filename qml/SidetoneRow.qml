import QtQuick
import qs.island

// How loud you hear your own voice, from 0 to 128 as headsetcontrol counts
// it. The headset gets the level when the pointer lets go, not on the way.
Column {
    id: root

    // `value` is the last level that worked, `wanted` the one on its way,
    // `error` why the last try failed, `tries` how many ended.
    property var control: null
    readonly property int maximum: 128
    readonly property var level: control?.wanted ?? control?.value ?? null
    readonly property int tries: control?.tries ?? 0
    signal picked(int level)

    // A try ended: back to the level that worked, if this one didn't. The
    // slider would keep the pointer's, since `value` may not have changed.
    onTriesChanged: {
        if (!slider.dragging)
            slider.held = -1;
    }

    spacing: Theme.spaceTiny

    ControlLabel {
        width: parent.width
        title: "Sidetone"
        hint: "Your own voice. Some headsets play it only while an app uses the microphone"
        error: root.control?.error ?? ""
        value: {
            if (slider.held < 0 && root.level === null)
                return "Not set";
            const level = Math.round(slider.shown * root.maximum);
            return level === 0 ? "Off" : `${level}`;
        }
    }

    Slider {
        id: slider

        width: parent.width
        icon: "hearing"
        value: (root.level ?? 0) / root.maximum
        onReleased: value => root.picked(Math.round(value * root.maximum))
    }
}
