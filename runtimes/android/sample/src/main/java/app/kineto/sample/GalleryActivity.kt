package app.kineto.sample

import android.app.Activity
import android.os.Bundle
import android.util.Log
import android.view.View
import android.widget.Button
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.Switch
import android.widget.TextView
import app.kineto.runtime.KinetoAudioDirector
import app.kineto.runtime.KinetoAudioLibrary
import app.kineto.runtime.KinetoPlayer
import app.kineto.runtime.KinetoPlayer.InputInfo
import app.kineto.runtime.KinetoPlayer.MachineInfo
import app.kineto.runtime.KinetoPlayerView
import app.kineto.runtime.KinetoRuntimeException
import org.json.JSONArray
import java.io.IOException

/**
 * Plays every document of the shared example gallery, with a control for each
 * state machine input and a log of states, listeners and sounds.
 */
class GalleryActivity : Activity() {
    private data class Document(val file: String, val title: String, val covers: String, val hint: String)

    lateinit var playerView: KinetoPlayerView
        private set
    lateinit var log: TextView
        private set
    var player: KinetoPlayer? = null
        private set

    private lateinit var about: TextView
    private lateinit var controls: LinearLayout
    private lateinit var playPause: Button
    private var machines: List<MachineInfo> = emptyList()
    private val states = HashMap<String, String?>()
    private val lines = ArrayDeque<String>()
    private var playing = true

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val picker = LinearLayout(this)
        playerView = KinetoPlayerView(this)
        about = TextView(this)
        controls = column()
        log = TextView(this)
        playPause = Button(this).apply { setOnClickListener { togglePlayback() } }
        val details = column().apply {
            addView(about)
            addView(playPause, LinearLayout.LayoutParams(WRAP, WRAP))
            addView(controls)
            addView(log)
        }
        setContentView(
            column().apply {
                fitsSystemWindows = true
                addView(HorizontalScrollView(context).apply { addView(picker) })
                addView(playerView, LinearLayout.LayoutParams(MATCH, 0, 3f))
                addView(ScrollView(context).apply { addView(details) }, LinearLayout.LayoutParams(MATCH, 0, 2f))
            },
        )

        playerView.onPointerEvent = { event, fired ->
            if (fired > 0) addLog("${event.name.lowercase()}: $fired listener(s)")
        }
        // The runtime has no state callback, so the page asks after each frame.
        playerView.onFrame = ::readStates

        val documents = catalogue()
        for (document in documents) {
            picker.addView(
                Button(this).apply {
                    text = document.title
                    contentDescription = document.file
                    setOnClickListener { open(document) }
                },
            )
        }
        val asked = intent.getStringExtra(EXTRA_FILE)
        open(documents.firstOrNull { it.file == asked } ?: documents.first())
    }

    private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }

    private fun catalogue(): List<Document> {
        val json = JSONArray(assets.open("$GALLERY_DIR/gallery.json").bufferedReader().use { it.readText() })
        return List(json.length()) { index ->
            val entry = json.getJSONObject(index)
            Document(
                file = entry.getString("file"),
                title = entry.getString("title"),
                covers = entry.getString("covers"),
                hint = entry.getString("try"),
            )
        }
    }

    private fun open(document: Document) {
        closePlayer()
        lines.clear()
        states.clear()
        log.text = ""
        controls.removeAllViews()
        about.text = "${document.covers}\n${document.hint}"
        try {
            val loaded = KinetoPlayer.loadAsset(this, "$GALLERY_DIR/${document.file}")
            player = loaded
            machines = loaded.stateMachines()
            playerView.audio = soundsFor(loaded)
            playerView.player = loaded
            setPlaying(true)
            for (machine in machines) {
                for (input in loaded.inputs(machine.id)) controls.addView(control(loaded, machine, input))
            }
        } catch (error: KinetoRuntimeException) {
            addLog("Unable to load ${document.file}: ${error.message}")
        } catch (error: IOException) {
            addLog("Unable to read ${document.file}: ${error.message}")
        }
    }

    /** A `.kvk` names its sounds and carries none: match them to the app's own files. */
    private fun soundsFor(loaded: KinetoPlayer): KinetoAudioDirector {
        val library = KinetoAudioLibrary()
        library.bindAssetDirectory(this, SOUNDS_DIR)
        return KinetoAudioDirector(this, loaded, library).apply {
            onPlay = { event -> addLog("sound ${event.sourceName ?: event.name}") }
            onMiss = { miss -> addLog("no sound: $miss") }
        }
    }

    private fun control(player: KinetoPlayer, machine: MachineInfo, input: InputInfo): View = when (input.kind) {
        InputInfo.Kind.BOOL -> Switch(this).apply {
            text = input.name
            isChecked = input.defaultBool
            setOnCheckedChangeListener { _, checked -> player.setBool(machine.id, input.name, checked) }
        }

        InputInfo.Kind.TRIGGER -> Button(this).apply {
            text = input.name
            setOnClickListener { player.setTrigger(machine.id, input.name) }
        }

        InputInfo.Kind.NUMBER -> column().apply {
            val label = TextView(context).apply { text = input.name }
            addView(label)
            addView(
                SeekBar(context).apply {
                    // The gallery's numbers all run from -1 or 0 to 1.
                    max = 200
                    progress = ((input.defaultNumber + 1) * 100).toInt()
                    setOnSeekBarChangeListener(
                        object : SeekBar.OnSeekBarChangeListener {
                            override fun onProgressChanged(bar: SeekBar, progress: Int, fromUser: Boolean) {
                                val value = progress / 100.0 - 1
                                player.setNumber(machine.id, input.name, value)
                                label.text = getString(R.string.number_value, input.name, value)
                            }

                            override fun onStartTrackingTouch(bar: SeekBar) = Unit

                            override fun onStopTrackingTouch(bar: SeekBar) = Unit
                        },
                    )
                },
            )
        }
    }

    private fun togglePlayback() {
        val current = player ?: return
        if (playing) current.pause() else current.play()
        setPlaying(!playing)
    }

    private fun setPlaying(value: Boolean) {
        playing = value
        playPause.setText(if (value) R.string.pause else R.string.play)
    }

    private fun readStates() {
        val current = player ?: return
        for (machine in machines) {
            val state = current.activeState(machine.id)
            if (states.containsKey(machine.id) && states[machine.id] == state) continue
            states[machine.id] = state
            addLog("state $state")
        }
    }

    private fun addLog(line: String) {
        Log.i(TAG, line)
        lines.addFirst(line)
        while (lines.size > LOG_LINES) lines.removeLast()
        log.text = lines.joinToString("\n")
    }

    private fun closePlayer() {
        playerView.audio = null
        playerView.player = null
        machines = emptyList()
        player?.close()
        player = null
    }

    override fun onDestroy() {
        playerView.onFrame = null
        closePlayer()
        super.onDestroy()
    }

    companion object {
        /** Opens this gallery file first, for example `button.kvk`. */
        const val EXTRA_FILE = "file"
        private const val GALLERY_DIR = "gallery"
        private const val SOUNDS_DIR = "sounds"
        private const val TAG = "KinetoGallery"
        private const val LOG_LINES = 30
        private const val MATCH = LinearLayout.LayoutParams.MATCH_PARENT
        private const val WRAP = LinearLayout.LayoutParams.WRAP_CONTENT
    }
}
