// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;
import android.app.Activity;
import android.os.*;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.DocumentsContract;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.inputmethod.EditorInfo;
import android.view.*;
import android.widget.*;
import org.json.*;
import java.io.*;
import java.util.UUID;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity implements SurfaceHolder.Callback {
    private final Handler main = new Handler(Looper.getMainLooper());
    private final java.util.concurrent.ExecutorService io = Executors.newSingleThreadExecutor();
    private TextView status;
    private Spinner nls;
    private EditText inputField;
    private boolean inputCommitted, inputShown;
    private int batchEditDepth;
    private String game;
    private long session;
    private SurfaceHolder activeSurface;
    private static final class SurfaceBinding {long session, generation;}
    private final java.util.IdentityHashMap<SurfaceHolder,SurfaceBinding> surfaces=new java.util.IdentityHashMap<>();
    private boolean resumed;
    // Process-scoped plain data and a weak owner; no Activity/View is retained.
    private static RetainedSession retainedProcessSession;
    private static java.lang.ref.WeakReference<MainActivity> sessionOwner=new java.lang.ref.WeakReference<>(null);
    private void retainSession() {
        if(session!=0 && sessionOwner.get()==this)retainedProcessSession=new RetainedSession(session,game,selectedNls,playing);
    }
    private static final class RetainedSession {
        long id; String game, nls; boolean playing;
        RetainedSession(long id,String game,String nls,boolean playing) {this.id=id;this.game=game;this.nls=nls;this.playing=playing;}
    }
    private boolean playing;
    private boolean importing;
    private Button importButton, playButton;
    private int importFiles;
    private long importBytes;
    private long down;
    private float px, py;
    private final Runnable poll = new Runnable() { public void run() {
        if (session != 0) {
            JSONObject r = command(object("op","status"));
            String phase = r.optString("phase");
            if (phase.equals("failed")) status.setText(r.optString("message"));
            else if (phase.equals("running")) status.setText("");
            else if (phase.equals("waiting_surface")) status.setText(r.optString("message","Waiting for display…"));
            else if (phase.equals("paused")) status.setText("Paused");
            else if (phase.equals("stopped")) library();
            syncSoftKeyboard();
        }
        main.postDelayed(this,250);
    }};
    private final Runnable syncKeyboard = this::syncSoftKeyboard;
    void showSoftKeyboard() {
        if (inputField == null || !playing || !resumed) return;
        inputField.setFocusable(true);
        inputField.setFocusableInTouchMode(true);
        inputField.requestFocus();
        inputField.post(() -> {
            if (inputField == null || !playing || !resumed || !inputShown) return;
            if (!inputField.hasFocus()) inputField.requestFocus();
            android.view.inputmethod.InputMethodManager ime =
                (android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
            boolean shown = false;
            if (ime != null) {
                // Explicit show (flags=0): SHOW_IMPLICIT can be ignored after
                // the user dismissed the keyboard via Back or the hide button.
                shown = ime.showSoftInput(inputField, 0);
                if (!shown) {
                    ime.restartInput(inputField);
                    shown = ime.showSoftInput(inputField, 0);
                }
            }
            if (!shown && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                WindowInsetsController controller = inputField.getWindowInsetsController();
                if (controller != null) controller.show(WindowInsets.Type.ime());
            }
        });
    }
    void clearInputBuffer() {
        batchEditDepth = 0;
        if (inputField == null) return;
        inputCommitted = true;
        try {
            Editable s = inputField.getText();
            if (s != null) {
                android.view.inputmethod.BaseInputConnection.removeComposingSpans(s);
                s.clear();
            }
        } finally {
            inputCommitted = false;
        }
    }
    /// Forward any non-composing prefix from the bridge editor to the engine
    /// while leaving any active IME composing span untouched so CJK Pinyin/Kana
    /// candidate selection continues uninterrupted.
    void flushCommittedInput() {
        if (inputField == null || inputCommitted || batchEditDepth > 0) return;
        Editable s = inputField.getText();
        if (s == null || s.length() == 0) return;
        int composingStart = android.view.inputmethod.BaseInputConnection.getComposingSpanStart(s);
        int composingEnd = android.view.inputmethod.BaseInputConnection.getComposingSpanEnd(s);
        if (composingStart > composingEnd) {
            int tmp = composingStart;
            composingStart = composingEnd;
            composingEnd = tmp;
        }
        int commitEnd = (composingStart >= 0 && composingEnd > composingStart) ? composingStart : s.length();
        if (commitEnd <= 0) return;
        String text = s.subSequence(0, commitEnd).toString();
        inputCommitted = true;
        try {
            s.delete(0, commitEnd);
        } finally {
            inputCommitted = false;
        }
        if (!text.isEmpty()) command(object("op", "text", "text", text));
    }
    /// Commit any remaining text (including active composing text) before an
    /// explicit submit or canvas tap.
    void flushAllInput() {
        if (inputField == null) return;
        Editable s = inputField.getText();
        if (s == null || s.length() == 0) return;
        batchEditDepth = 0;
        android.view.inputmethod.BaseInputConnection.removeComposingSpans(s);
        flushCommittedInput();
    }
    void sendBackspace(int count) {
        if (count <= 0 || session == 0) return;
        command(object("op", "backspace", "count", count));
    }
    /// Transparent EditText bridge that preserves IME composing spans and
    /// forwards backspaces past the local composing buffer to the engine.
    private final class InputBridge extends EditText {
        InputBridge(android.content.Context context) { super(context); }
        @Override public android.view.inputmethod.InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            batchEditDepth = 0;
            android.view.inputmethod.InputConnection base = super.onCreateInputConnection(outAttrs);
            if (base == null) return null;
            return new android.view.inputmethod.InputConnectionWrapper(base, true) {
                @Override public boolean beginBatchEdit() {
                    batchEditDepth++;
                    return super.beginBatchEdit();
                }
                @Override public boolean endBatchEdit() {
                    boolean result = super.endBatchEdit();
                    if (batchEditDepth > 0) batchEditDepth--;
                    if (batchEditDepth == 0) flushCommittedInput();
                    return result;
                }
                @Override public boolean commitText(CharSequence text, int newCursorPosition) {
                    boolean result = super.commitText(text, newCursorPosition);
                    if (batchEditDepth == 0) flushCommittedInput();
                    return result;
                }
                @Override public boolean finishComposingText() {
                    boolean result = super.finishComposingText();
                    if (batchEditDepth == 0) flushCommittedInput();
                    return result;
                }
                @Override public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                    Editable s = getText();
                    int selStart = Math.max(0, getSelectionStart());
                    int selEnd = Math.max(0, getSelectionEnd());
                    int available = (s == null || s.length() == 0) ? 0 : Math.min(selStart, selEnd);
                    int extra = (selStart == selEnd && beforeLength > available) ? (beforeLength - available) : 0;
                    boolean result = super.deleteSurroundingText(beforeLength, afterLength);
                    if (extra > 0) sendBackspace(extra);
                    return result;
                }
                @Override public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
                    Editable s = getText();
                    int selStart = Math.max(0, getSelectionStart());
                    int selEnd = Math.max(0, getSelectionEnd());
                    int end = Math.min(selStart, selEnd);
                    int available = (s == null || end <= 0) ? 0 : Character.codePointCount(s, 0, Math.min(end, s.length()));
                    int extra = (selStart == selEnd && beforeLength > available) ? (beforeLength - available) : 0;
                    boolean result = super.deleteSurroundingTextInCodePoints(beforeLength, afterLength);
                    if (extra > 0) sendBackspace(extra);
                    return result;
                }
                @Override public boolean sendKeyEvent(KeyEvent event) {
                    if (event != null && event.getKeyCode() == KeyEvent.KEYCODE_DEL) {
                        Editable s = getText();
                        if (s == null || s.length() == 0) {
                            if (event.getAction() == KeyEvent.ACTION_DOWN) sendBackspace(1);
                            return true;
                        }
                    }
                    return super.sendKeyEvent(event);
                }
            };
        }
        @Override public boolean onKeyDown(int keyCode, KeyEvent event) {
            if (keyCode == KeyEvent.KEYCODE_DEL) {
                Editable s = getText();
                if (s == null || s.length() == 0) {
                    sendBackspace(1);
                    return true;
                }
            }
            return super.onKeyDown(keyCode, event);
        }
        @Override public boolean onKeyUp(int keyCode, KeyEvent event) {
            if (keyCode == KeyEvent.KEYCODE_DEL) {
                Editable s = getText();
                if (s == null || s.length() == 0) return true;
            }
            return super.onKeyUp(keyCode, event);
        }
    }
    void hideSoftKeyboard() {
        if (inputField == null) return;
        android.view.inputmethod.InputMethodManager ime =
            (android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
        if (ime != null) ime.hideSoftInputFromWindow(inputField.getWindowToken(), 0);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsetsController controller = inputField.getWindowInsetsController();
            if (controller != null) controller.hide(WindowInsets.Type.ime());
        }
        clearInputBuffer();
        inputField.clearFocus();
    }
    /// Raise or dismiss the soft keyboard as the engine's text field takes,
    /// re-requests (after user dismissal), or releases focus. The engine, not
    /// this shell, owns editing and painting.
    void syncSoftKeyboard() {
        if (inputField == null || session == 0 || !resumed || !hasWindowFocus()) return;
        JSONObject r = command(object("op","text_input_state"));
        boolean wanted = r.optBoolean("wanted", false) || r.optLong("wanted", 0) > 0;
        boolean focused = r.optBoolean("focused", false);
        if (focused && (wanted || !inputShown)) {
            inputShown = true;
            // A repeated tap can reopen the IME while it still owns a composing span.
            showSoftKeyboard();
        } else if (!focused && inputShown) {
            inputShown = false;
            hideSoftKeyboard();
        }
    }
    static JSONObject object(Object... pairs) {
        JSONObject result = new JSONObject();
        try { for(int i=0;i<pairs.length;i+=2) result.put((String)pairs[i],pairs[i+1]); }
        catch(JSONException e) { throw new IllegalArgumentException(e); }
        return result;
    }
    static JSONObject parse(String value) {try {return new JSONObject(value);} catch(JSONException e) {return object("error",e.toString());}}
    JSONObject command(JSONObject request) {return session==0 ? new JSONObject() : parse(Native.command(session,request.toString()));}
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        game=getPreferences(0).getString("game",null);
        JSONObject init=parse(Native.initialize(getApplicationContext()));
        RetainedSession retained=(RetainedSession)getLastNonConfigurationInstance();
        if(retained==null)retained=retainedProcessSession;
        sessionOwner=new java.lang.ref.WeakReference<>(this);
        if(retained!=null && retained.playing && retained.id!=0) {
            game=retained.game;selectedNls=retained.nls;session=retained.id;showPlayer();
        } else library();
        if(init.has("error"))status.setText(init.optString("error"));main.post(poll);
    }
    LinearLayout layout() {
        LinearLayout root=new LinearLayout(this);root.setOrientation(LinearLayout.VERTICAL);root.setPadding(16,16,16,16);
        if (playing) setContentView(root);
        else {
            ScrollView scroll = new ScrollView(this);
            scroll.addView(root);
            setContentView(scroll);
        }
        return root;
    }
    Button button(LinearLayout root,String title,Runnable run) {
        Button b=new Button(this);b.setText(title);b.setOnClickListener(v->run.run());root.addView(b);return b;
    }
    void library() {
        stop();playing=false;applySystemBars();
        LinearLayout root=layout();
        ImageView icon=new ImageView(this);icon.setImageResource(org.crysirror.player.R.mipmap.ic_launcher);root.addView(icon,new LinearLayout.LayoutParams(128,128));
        TextView title=new TextView(this);title.setText("CrySirror");title.setTextSize(30);root.addView(title);
        status=new TextView(this);status.setText("Choose an installed game or open a game folder.");root.addView(status);
        nls=new Spinner(this);root.addView(nls);
        importButton=button(root,"Open game folder…",()->startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),1));
        importButton.setEnabled(!importing);
        Button play=button(root,"Play",this::play);playButton=play;play.setEnabled(false);
        for (String path : installedPaths()) {
            Button item = button(root, getPreferences(0).getString("label:"+path, new File(path).getName()), () -> {
                if (importing) return;
                if (!path.equals(game)) stop();
                game=path;
                getPreferences(0).edit().putString("game",path).apply();
                play.setEnabled(false);
                probe(play,path);
            });
            item.setEnabled(!importing);
        }
        if(game!=null) probe(play,game);
    }
    void probe(Button play,String path) {
        status.setText("Detecting engine…");
        io.execute(()-> {
            JSONObject info=parse(Native.probe(path));
            main.post(()-> {
                if(playing || isFinishing() || isDestroyed() || play != playButton || !path.equals(game)) return;
                if(info.has("error")) {status.setText(info.optString("error"));return;}
                java.util.ArrayList<String> choices=new java.util.ArrayList<>();choices.add("auto");
                JSONArray options=info.optJSONArray("nls_options");if(options!=null) for(int i=0;i<options.length();i++) choices.add(options.optString(i));
                nls.setAdapter(new ArrayAdapter<>(this,android.R.layout.simple_spinner_dropdown_item,choices));
                status.setText(info.optString("title")+" · "+info.optString("engine"));play.setEnabled(!importing);
            });
        });
    }
    String selectedNls="auto";
    void play() {
        if(importing)return;
        Object choice=nls.getSelectedItem();
        selectedNls=choice==null?"auto":choice.toString();showPlayer();
    }
    void showPlayer() {
        playing=true;applySystemBars();
        LinearLayout root=layout();
        status=new TextView(this);status.setText("Loading…");root.addView(status);
        SurfaceView view=new SurfaceView(this);root.addView(view,new LinearLayout.LayoutParams(-1,0,1));activeSurface=view.getHolder();activeSurface.addCallback(this);
        inputField=new InputBridge(this);
        inputField.setSingleLine(true);
        inputField.setBackground(null);
        inputField.setTextColor(0x00000000);
        inputField.setTextSize(1f);
        inputField.setCursorVisible(false);
        inputField.setImeOptions(EditorInfo.IME_ACTION_DONE|EditorInfo.IME_FLAG_NO_EXTRACT_UI|EditorInfo.IME_FLAG_NO_FULLSCREEN);
        inputField.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        inputField.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s,int start,int count,int after) {}
            @Override public void onTextChanged(CharSequence s,int start,int before,int count) {}
            @Override public void afterTextChanged(Editable s) {
                if(inputCommitted || batchEditDepth>0)return;
                // InputConnection can finish applying its composing spans after
                // this callback. Inspect them once the current IME call returns.
                EditText editor = inputField;
                editor.post(() -> { if (inputField == editor) flushCommittedInput(); });
            }
        });
        // The engine submits a text field on Enter, which is an InputFrame key
        // bit, not text. Flush any remaining composing text, then map Enter.
        inputField.setOnEditorActionListener((v,action,event)-> {
            if(action==EditorInfo.IME_ACTION_DONE||action==EditorInfo.IME_ACTION_GO
                || action==EditorInfo.IME_ACTION_SEND||action==EditorInfo.IME_ACTION_NEXT
                || (event!=null && event.getKeyCode()==KeyEvent.KEYCODE_ENTER)) {
                if(event!=null && event.getAction()!=KeyEvent.ACTION_DOWN) return true;
                flushAllInput();
                command(object("op","input","x",px,"y",py,"down",1L<<0));
                command(object("op","input","x",px,"y",py,"down",0));
                return true;
            }
            return false;
        });
        root.addView(inputField,new LinearLayout.LayoutParams(1,1));
        view.setOnTouchListener((v,event)-> {
            if(!playing || view.getHolder()!=activeSurface)return false;
            android.graphics.Rect frame=view.getHolder().getSurfaceFrame();
            if (view.getWidth()<=0 || view.getHeight()<=0 || frame.isEmpty()) return false;
            px=event.getX()*frame.width()/view.getWidth();
            py=event.getY()*frame.height()/view.getHeight();
            if (!Float.isFinite(px) || !Float.isFinite(py)) return false;
            if(event.getActionMasked()==MotionEvent.ACTION_DOWN && inputShown) flushAllInput();
            int action=event.getActionMasked();boolean pressed=action!=MotionEvent.ACTION_UP && action!=MotionEvent.ACTION_CANCEL;
            if(pressed)down|=1L<<16;else down&=~(1L<<16);
            command(object("op","input","x",px,"y",py,"down",down));return true;
        });
        button(root,"Menu",()-> {command(object("op","input","x",px,"y",py,"down",1L<<17));command(object("op","input","x",px,"y",py,"down",0));});
        button(root,"Close game",()->command(object("op","close")));
        button(root,"Library",this::library);
    }
    void applySystemBars() {
        View decor=getWindow().getDecorView();
        if(Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            getWindow().setDecorFitsSystemWindows(!playing);
            WindowInsetsController controller=getWindow().getInsetsController();
            if(controller!=null) {
                if(playing) {
                    controller.hide(WindowInsets.Type.systemBars());
                    controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                } else controller.show(WindowInsets.Type.systemBars());
            }
        } else {
            int flags=View.SYSTEM_UI_FLAG_LAYOUT_STABLE|View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION|View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN;
            if(playing) flags|=View.SYSTEM_UI_FLAG_HIDE_NAVIGATION|View.SYSTEM_UI_FLAG_FULLSCREEN|View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY;
            decor.setSystemUiVisibility(flags);
        }
    }
    @Override public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if(hasFocus) {
            applySystemBars();
            if(playing) main.post(syncKeyboard);
        }
    }
    @Override public void surfaceCreated(SurfaceHolder holder) {if(holder==activeSurface)surfaces.put(holder,new SurfaceBinding());}
    @Override public void surfaceChanged(SurfaceHolder holder,int format,int width,int height) {
        if(!playing || holder!=activeSurface) return;
        SurfaceBinding binding=surfaces.get(holder);
        if(binding==null) {binding=new SurfaceBinding();surfaces.put(holder,binding);}
        if(session==0) {
            String saves=stateDirectory(game).getAbsolutePath();
            JSONObject r=parse(Native.start(object("game",game,"state_dir",saves,"nls",selectedNls).toString(),holder.getSurface(),width,height));
            session=r.optLong("session",0);binding.session=session;binding.generation=r.optLong("surface_generation",0);
            if(r.has("error"))status.setText(r.optString("error"));
            command(object("op","pause","paused",!resumed));
            retainSession();
        } else if(binding.generation==0) {
            JSONObject r=parse(Native.attach(session,holder.getSurface(),width,height));
            binding.session=session;binding.generation=r.optLong("surface_generation",0);
            if(r.has("error"))status.setText(r.optString("error"));
        } else command(object("op","resize","width",width,"height",height));
    }
    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        SurfaceBinding binding=surfaces.remove(holder);
        if(holder==activeSurface)down=0;
        if(binding!=null && binding.session!=0 && binding.session==session && binding.generation!=0) {
            JSONObject r=parse(Native.detach(binding.session,binding.generation));
            if(r.has("error") && holder==activeSurface)status.setText(r.optString("error"));
        }
    }
    void stop() {
        // Clear the Java handle first: callbacks caused by removing the view
        // cannot detach/destroy a subsequently selected game.
        long old=session;session=0;activeSurface=null;down=0;
        main.removeCallbacks(syncKeyboard);
        hideSoftKeyboard();inputField=null;inputShown=false;batchEditDepth=0;
        surfaces.clear();
        boolean transferred=retainedProcessSession!=null && retainedProcessSession.id==old && sessionOwner.get()!=this;
        if(old!=0 && !transferred)Native.destroy(old);
        if(!transferred && retainedProcessSession!=null && retainedProcessSession.id==old)retainedProcessSession=null;
    }
    long keyMask(int key) {
        switch(key) {
        case KeyEvent.KEYCODE_ENTER:return 1;case KeyEvent.KEYCODE_SPACE:return 2;
        case KeyEvent.KEYCODE_DPAD_LEFT:return 1L<<2;case KeyEvent.KEYCODE_DPAD_RIGHT:return 1L<<3;
        case KeyEvent.KEYCODE_DPAD_UP:return 1L<<4;case KeyEvent.KEYCODE_DPAD_DOWN:return 1L<<5;
        case KeyEvent.KEYCODE_TAB:return 1L<<6;case KeyEvent.KEYCODE_SHIFT_LEFT:case KeyEvent.KEYCODE_SHIFT_RIGHT:return 1L<<11;
        case KeyEvent.KEYCODE_CTRL_LEFT:case KeyEvent.KEYCODE_CTRL_RIGHT:return 1L<<12;
        case KeyEvent.KEYCODE_ESCAPE:return 1L<<19;default:return 0;
        }
    }
    @Override public boolean onKeyDown(int key,KeyEvent event) {
        long mask=keyMask(key);if(playing && mask!=0) {down|=mask;command(object("op","input","x",px,"y",py,"down",down));return true;}return super.onKeyDown(key,event);
    }
    @Override public boolean onKeyUp(int key,KeyEvent event) {
        long mask=keyMask(key);if(playing && mask!=0) {down&=~mask;command(object("op","input","x",px,"y",py,"down",down));return true;}return super.onKeyUp(key,event);
    }
    @Override protected void onPause() {resumed=false;down=0;command(object("op","pause","paused",true));super.onPause();}
    @Override protected void onResume() {super.onResume();resumed=true;command(object("op","pause","paused",false));}
    @Override public Object onRetainNonConfigurationInstance() {
        retainSession();return new RetainedSession(session,game,selectedNls,playing);
    }
    @Override protected void onDestroy() {
        main.removeCallbacks(poll);
        for(SurfaceBinding binding:new java.util.ArrayList<>(surfaces.values())) {
            if(binding.session==session && binding.generation!=0)Native.detach(binding.session,binding.generation);
        }
        surfaces.clear();activeSurface=null;
        if(isFinishing())stop();else retainSession();
        io.shutdownNow();super.onDestroy();
    }
    @Override public void onBackPressed() {if(playing) {command(object("op","input","x",px,"y",py,"down",1L<<17));command(object("op","input","x",px,"y",py,"down",0));}else super.onBackPressed();}
    @Override protected void onActivityResult(int request,int result,Intent data) {
        super.onActivityResult(request,result,data);
        if(request!=1 || result!=RESULT_OK || data==null || data.getData()==null)return;
        Uri tree=data.getData();importing=true;playButton.setEnabled(false);importButton.setEnabled(false);status.setText("Importing game files…");
        File destination=new File(getFilesDir(),"importing/"+UUID.randomUUID());
        io.execute(()-> {
            try {
                String existing=getPreferences(0).getString("tree:"+tree,null);
                if(existing!=null && new File(existing).isDirectory() && new File(getFilesDir(),"games").equals(new File(existing).getParentFile())) {
                    main.post(()->acceptFolder(tree,existing));return;
                }
                String direct=directPath(tree);
                if(direct!=null && !parse(Native.probe(direct)).has("error")) {
                    main.post(()->acceptFolder(tree,direct));return;
                }
                importFiles=0;importBytes=0;
                importTree(tree,DocumentsContract.getTreeDocumentId(tree),destination,0);
                File ready=new File(getFilesDir(),"games/"+destination.getName());
                if(!ready.getParentFile().isDirectory() && !ready.getParentFile().mkdirs()) throw new IOException("Create library");
                if(!destination.renameTo(ready)) throw new IOException("Publish imported game");
                main.post(()->acceptFolder(tree,ready.getAbsolutePath()));
            } catch(Exception e) {removeImport(destination);main.post(()-> {importing=false;if(!isDestroyed()&&!isFinishing()) {library();status.setText("Import failed: "+e.getMessage());}});}
        });
    }
    String importedFolderName(Uri tree) {
        try {
            String id=DocumentsContract.getTreeDocumentId(tree);
            String tail=id.contains(":")?id.substring(id.lastIndexOf(':')+1):id;
            tail=tail.substring(tail.lastIndexOf('/')+1);
            return tail.isEmpty()?"":tail;
        } catch(Exception e) {return "";}
    }
    String directPath(Uri tree) {
        try {
            if(!"com.android.externalstorage.documents".equals(tree.getAuthority()))return null;
            String id=DocumentsContract.getTreeDocumentId(tree);
            int colon=id.indexOf(':');
            if(colon<0)return null;
            String volume=id.substring(0,colon),relative=id.substring(colon+1);
            if(volume.isEmpty() || volume.contains("/") || volume.contains("\\") || volume.contains(".."))return null;
            String root;
            if(volume.equalsIgnoreCase("primary")) root=android.os.Environment.getExternalStorageDirectory().getAbsolutePath();
            else if(volume.equalsIgnoreCase("home")) return null;
            else root="/storage/"+volume;
            File target=relative.isEmpty()?new File(root):new File(root,relative);
            // Only report a path the engine can actually open.
            File canonicalRoot=new File(root).getCanonicalFile();
            target=target.getCanonicalFile();
            if (!target.toPath().startsWith(canonicalRoot.toPath())) return null;
            if(!target.isDirectory() || !target.canRead())return null;
            File[] probe=target.listFiles();
            if(probe==null || probe.length==0)return null;
            return target.getAbsolutePath();
        } catch(Exception e) {return null;}
    }
    // SAF documents are opaque URIs, not filesystem paths. Import through the
    // provider, keep original bytes/names and give Rust an app-owned capability root.
    java.util.Set<String> installedPaths() {
        java.util.Set<String> paths=new java.util.TreeSet<>(getPreferences(0).getStringSet("library",java.util.Collections.emptySet()));
        File[] imports=new File(getFilesDir(),"games").listFiles(File::isDirectory);
        if(imports!=null) for(File dir:imports) paths.add(dir.getAbsolutePath());
        if(game!=null) paths.add(game);
        return paths;
    }
    File stateDirectory(String path) {
        File folder=new File(path);
        // Imported games retain the UUID used by the original host.
        String id=new File(getFilesDir(),"games").equals(folder.getParentFile())
            ? folder.getName()
            : "direct-"+UUID.nameUUIDFromBytes(path.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        return new File(getFilesDir(),"saves/"+id);
    }
    void acceptFolder(Uri tree,String path) {
        java.util.Set<String> paths=new java.util.HashSet<>(getPreferences(0).getStringSet("library",java.util.Collections.emptySet()));
        paths.add(path);
        getPreferences(0).edit().putStringSet("library",paths).putString("tree:"+tree,path)
            .putString("game",path).putString("label:"+path,importedFolderName(tree)).apply();
        game=path; importing=false;
        if(!isFinishing() && !isDestroyed()) library();
    }
    void removeImport(File file) {
        File[] children=file.listFiles();if(children!=null)for(File child:children)removeImport(child);
        file.delete();
    }
    void importTree(Uri tree,String id,File destination,int depth) throws Exception {
        if(Thread.currentThread().isInterrupted())throw new IOException("Import cancelled");
        if(depth>64)throw new IOException("Folder depth limit");
        if(!destination.mkdirs() && !destination.isDirectory())throw new IOException("Create game folder");
        Uri children=DocumentsContract.buildChildDocumentsUriUsingTree(tree,id);
        try(Cursor c=getContentResolver().query(children,new String[]{DocumentsContract.Document.COLUMN_DOCUMENT_ID,DocumentsContract.Document.COLUMN_DISPLAY_NAME,DocumentsContract.Document.COLUMN_MIME_TYPE},null,null,null)) {
            if(c==null)throw new IOException("Read game folder");
            while(c.moveToNext()) {
                if(++importFiles>200000)throw new IOException("File count limit");
                String child=c.getString(0),name=c.getString(1),mime=c.getString(2);
                if(name==null || name.isEmpty() || name.equals(".") || name.equals("..") || name.contains("/") || name.contains("\\") || name.indexOf(0)>=0)throw new IOException("Invalid filename");
                File target=new File(destination,name);if(target.exists())throw new IOException("Duplicate filename: "+name);
                if(DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {importTree(tree,child,target,depth+1);continue;}
                Uri uri=DocumentsContract.buildDocumentUriUsingTree(tree,child);
                try(InputStream in=getContentResolver().openInputStream(uri);OutputStream out=new FileOutputStream(target)) {
                    if(in==null)throw new IOException("Cannot read "+name);
                    byte[] buffer=new byte[131072];int n;
                    while((n=in.read(buffer))!=-1) {if(Thread.currentThread().isInterrupted())throw new IOException("Import cancelled");importBytes+=n;if(importBytes>32L*1024*1024*1024)throw new IOException("Import exceeds 32 GiB");out.write(buffer,0,n);}
                }
            }
        }
    }
}
