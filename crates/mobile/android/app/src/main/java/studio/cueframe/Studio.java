package studio.cueframe;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.widget.*;
import org.json.*;
import java.io.*;
import static java.nio.charset.StandardCharsets.UTF_8;

public final class Studio extends Activity {
    private static final int OPEN = 1, EXPORT = 2;
    private String original, scene;
    private JSONObject story;
    private LinearLayout list;

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        Object[] previous = (Object[]) getLastNonConfigurationInstance();
        if (previous != null) {
            original = (String) previous[0];
            scene = (String) previous[1];
            story = (JSONObject) previous[2];
        }
        ScrollView scroll = new ScrollView(this);
        list = new LinearLayout(this);
        list.setOrientation(LinearLayout.VERTICAL);
        int margin = Math.round(20 * getResources().getDisplayMetrics().density);
        list.setPadding(margin, margin, margin, margin);
        scroll.addView(list);
        setContentView(scroll);
        drawStory();
    }

    @Override public Object onRetainNonConfigurationInstance() { return new Object[]{original, scene, story}; }

    private void label(String title, int size) {
        TextView text = new TextView(this);
        text.setText(title);
        text.setTextSize(size);
        text.setPadding(0, 24, 0, 12);
        list.addView(text);
    }

    private void button(String title, Runnable action) {
        Button button = new Button(this);
        button.setText(title);
        button.setAllCaps(false);
        button.setTextColor(0xff73e3cb);
        button.setOnClickListener(view -> action.run());
        list.addView(button);
    }

    private void drawStory() {
        list.removeAllViews();
        label(story == null ? "Cueframe" : story.optString("title"), 26);
        if (story == null || !story.optBoolean("changed")) {
            button("Open project.json", () -> startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("application/json"), OPEN));
        }
        label("Metadata only. Playback, recording, generation and rendering are unavailable.", 14);
        if (story == null) return;
        button("All scenes", () -> update(original, null, null, null, false));
        JSONArray scenes = story.optJSONArray("scenes");
        for (int index = 0; index < scenes.length(); index++) {
            JSONObject chapter = scenes.optJSONObject(index);
            String id = chapter.optString("id");
            button((id.equals(scene) ? "✓ " : "") + chapter.optString("name"),
                () -> update(original, id, null, null, false));
        }
        JSONArray clips = story.optJSONArray("clips");
        for (int index = 0; index < clips.length(); index++) {
            JSONObject clip = clips.optJSONObject(index);
            label(clip.optString("label"), 17);
            button("Trim start 0.1s", () -> update(original, scene, clip, "start", false));
            button("Trim end 0.1s", () -> update(original, scene, clip, "end", false));
        }
        label("Review draft", 22);
        label(story.optString("review"), 16);
        if (story.optBoolean("changed")) {
            button("Export copy", () -> startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("application/json")
                .putExtra(Intent.EXTRA_TITLE, "Cueframe draft.json"), EXPORT));
            button("Discard edits", () -> update(original, null, null, null, true));
        }
    }

    private void update(String source, String selected, JSONObject clip, String edge, boolean reset) {
        try {
            JSONObject request = new JSONObject().put("original", source).put("scene", selected);
            if (!reset) request.put("draft", story.getString("draft"));
            if (clip != null) request.put("trim", new JSONObject().put("track", clip.getString("track"))
                .put("clip", clip.getString("clip")).put("edge", edge));
            byte[] response = Editor.edit(request.toString().getBytes(UTF_8));
            if (response == null) throw new IOException("Cannot read this document.");
            JSONObject result = new JSONObject(new String(response, UTF_8));
            if (result.has("error")) throw new IOException(result.getString("error"));
            story = result;
            scene = selected;
            original = source;
            drawStory();
        } catch (Exception error) { Toast.makeText(this, error.getMessage(), Toast.LENGTH_LONG).show(); }
    }

    @Override protected void onActivityResult(int action, int result, Intent data) {
        super.onActivityResult(action, result, data);
        if (result != RESULT_OK || data == null || data.getData() == null) return;
        try {
            if (action == OPEN) {
                try (InputStream input = getContentResolver().openInputStream(data.getData())) {
                    if (input == null) throw new IOException("Cannot open this document.");
                    update(new String(input.readAllBytes(), UTF_8), null, null, null, true);
                }
            } else if (action == EXPORT && story != null) {
                try (OutputStream output = getContentResolver().openOutputStream(data.getData())) {
                    if (output == null) throw new IOException("Cannot save this copy.");
                    output.write(story.getString("draft").getBytes(UTF_8));
                }
            }
        } catch (Exception error) { Toast.makeText(this, error.getMessage(), Toast.LENGTH_LONG).show(); }
    }
}
