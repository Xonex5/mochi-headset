import QtQuick
import qs.island

// The line above a control: its name, then a hint, or why the last try to
// set it failed, and its value at the end. One line high in every case, so
// an error moves nothing.
Item {
    id: root

    property string title: ""
    property string hint: ""
    property string error: ""
    property string value: ""

    implicitHeight: Theme.textBody + Theme.spaceSmall

    Text {
        id: name

        anchors.verticalCenter: parent.verticalCenter
        text: root.title
        color: Theme.foreground
        font.pixelSize: Theme.textBody
        font.family: Theme.fontFamily
        font.weight: Theme.weightLabel
    }

    Text {
        anchors.left: name.right
        anchors.leftMargin: Theme.spaceMedium
        anchors.right: amount.left
        anchors.rightMargin: Theme.spaceMedium
        anchors.verticalCenter: parent.verticalCenter
        text: root.error !== "" ? root.error : root.hint
        textFormat: Text.PlainText
        elide: Text.ElideRight
        color: root.error !== "" ? Theme.danger : Theme.muted
        font.pixelSize: Theme.textCaption
        font.family: Theme.fontFamily
    }

    Text {
        id: amount

        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        text: root.value
        color: Theme.muted
        font.pixelSize: Theme.textCaption
        font.family: Theme.fontFamily
        font.weight: Theme.weightLabel
    }
}
