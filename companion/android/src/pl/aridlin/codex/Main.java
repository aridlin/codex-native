package pl.aridlin.codex;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.net.Uri;
import android.os.*;
import android.view.*;
import android.widget.*;
import java.util.concurrent.*;
import java.io.*;
import org.json.*;
import static pl.aridlin.codex.Press.*;

public final class Main extends Activity {
    private Press ui;
    private LinearLayout root,body,controls;
    private ScrollView scroll;
    private TextView status,title;
    private EditText composer;
    private Pair pair;
    private volatile long generation;
    private volatile String selected="";
    private volatile Tunnel live;
    private boolean started,connected,busy;
    private String previous="",phase="",turn="",fileName="",payload="",pendingLink="";
    private BlockingQueue<JSONObject> actions=new ArrayBlockingQueue<>(1);
    private int page;
    private byte[] download;

    @Override public void onCreate(Bundle b) {
        super.onCreate(b);
        ui=new Press(this);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        root=ui.box(false);root.setBackgroundColor(PAPER);
        setContentView(root);
        root.setOnApplyWindowInsetsListener((v,ins)->{
            if (Build.VERSION.SDK_INT>=30) {
                android.graphics.Insets a=ins.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.ime()|WindowInsets.Type.displayCutout());
                v.setPadding(ui.d(12)+a.left,ui.d(9)+a.top,ui.d(12)+a.right,ui.d(8)+a.bottom);
            } else ui.pad(v,12,10);
            return ins;
        });
        try { pair=Pair.read(this); } catch(Exception e){toast("Could not unlock saved phone pairing");}
        showHome();
        incoming(getIntent());
    }
    @Override public void onNewIntent(Intent i){super.onNewIntent(i);incoming(i);}
    private void incoming(Intent i) {
        if(i==null||i.getData()==null)return;
        String link=i.getDataString(); i.setData(null);
        if(pair!=null){toast("Forget the current laptop before pairing another");return;}
        pendingLink=link;showHome();
    }
    @Override public void onStart(){super.onStart();started=true;if(pair!=null)startLink();}
    @Override public void onStop(){started=false;disconnect();super.onStop();}
    @SuppressWarnings("deprecation")
    @Override public void onBackPressed(){if (page==2)showHome();else super.onBackPressed();}
    private void toast(String text){Toast.makeText(this,text,Toast.LENGTH_LONG).show();}
    private void status(String text,boolean online){
        connected=online;status.setText(text);status.setTextColor(online?GREEN:MUTE);
    }
    private void reset(String heading){
        root.removeAllViews();previous="";
        LinearLayout row=ui.box(true);
        if(page==2)row.addView(ui.key("‹",false,this::showHome));
        title=ui.label(heading,15,INK);title.setMaxLines(1);title.setEllipsize(android.text.TextUtils.TruncateAt.END);
        ui.fill(row,title);
        if(pair!=null)row.addView(ui.key("LINK",false,this::manage));
        ui.add(root,row);
        status=ui.label("",12,GREEN);ui.add(root,status);
        status(connected?"●  CONNECTED":"○  OFFLINE",connected);
        scroll=new ScrollView(this);body=ui.box(false);scroll.addView(body);
        root.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));
        controls=ui.box(false);root.addView(controls);
        composer=null;
    }
    private void banner(String heading){
        TextView hero=ui.label(heading,36,PAPER);
        hero.setTypeface(Typeface.create("sans-serif-black",Typeface.NORMAL));
        hero.setBackground(ui.new Plate(true,true));ui.pad(hero,14,20);ui.add(body,hero);
    }
    private void showHome(){
        if(busy){toast("Waiting for the desktop");return;}
        if(composer!=null && (composer.length()>0 || !payload.isEmpty())){
            confirm("Discard this phone draft?",()->{composer=null;fileName="";payload="";showHome();});return;
        }
        selected="";page=pair==null?0:1;reset("///   CODEX  /  NATIVE");
        if(pair==null){
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            status("ANDROID    /    COMPANION",false);
            banner("PAIR");
            ui.add(body,ui.label("01    ON YOUR LAPTOP",14,GREEN));
            ui.add(body,ui.label("Open Remote → Android → Pair phone in Codex Native.",16,INK));
            ui.add(body,ui.label("02    ON THIS PHONE",14,GREEN));
            ui.add(body,ui.label("Scan the QR with your camera, or paste the invitation below. Check the six digits on both screens.",16,INK));
            EditText field=ui.input("Paste pairing link");
            field.setText(pendingLink);field.setMaxLines(2);
            field.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD|android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            ui.add(body,field);
            ui.add(body,ui.key("CONNECT LAPTOP    ›",true,()->{
                try{
                    Pair candidate=new Pair(field.getText().toString().trim());
                    candidate.save(this);
                    pair=candidate;pendingLink="";field.setText("");showHome();startLink();
                }catch(IllegalArgumentException e){toast("Use the full Codex Native pairing link");}
                catch(Exception e){toast("Could not save an encrypted pairing");}
            }));
            ui.add(body,ui.label("Pair once. Your phone remembers this laptop until you forget it.",13,MUTE));
        }else{
            banner("CHATS");
            ui.add(controls,ui.key("+   NEW CHAT",true,()->command(msg("new"))));
            if(!pair.invite.isEmpty() && !connected)waiting(pair);
        }
    }
    private void waiting(Pair p){
        try{
            body.removeAllViews();banner(p.code());
            ui.add(body,ui.label("CHECK THE CODE",14,GREEN));
            ui.add(body,ui.label("If these digits match the laptop, choose Match & pair there. Keep this screen open.",16,INK));
        }catch(Exception e){toast("Failed to generate code");}
    }
    private void confirm(String text,Runnable run){
        new AlertDialog.Builder(this).setMessage(text).setPositiveButton("Confirm",(d,i)->run.run()).setNegativeButton("Cancel",null).show();
    }
    private void manage(){
        new AlertDialog.Builder(this).setTitle("Laptop link")
            .setMessage("Access survives restarts. To revoke this phone, choose Forget on the laptop too.")
            .setPositiveButton("Reconnect",(d,i)->startLink())
            .setNeutralButton("Forget laptop",(d,i)->confirm("Remove saved pairing from this phone?",()->{
                disconnect();
                try{Pair.forget(this);pair=null;composer=null;payload="";fileName="";showHome();}
                catch(Exception e){toast("Could not remove saved pairing");}
            })).setNegativeButton("Close",null).show();
    }

    private static JSONObject msg(String op,Object... params){
        try{
            JSONObject o=new JSONObject().put("op",op);
            for(int i=0;i<params.length;i+=2)o.put((String)params[i],params[i+1]);
            return o;
        }catch(JSONException e){throw new IllegalArgumentException(e);}
    }
    private void command(JSONObject o){
        if(!connected || busy){toast(busy?"Waiting for the desktop":"Waiting for the laptop to reconnect");return;}
        busy=actions.offer(o);
    }
    private void disconnect(){
        generation++;
        Tunnel t=live;if(t!=null)t.close();
        actions.clear();
        if(busy)toast("Check the chat before retrying. Delivery uncertain.");
        busy=false;connected=false;
    }
    private void startLink(){
        disconnect();if(!started || pair==null)return;
        status("○  CONNECTING",false);
        final long id=generation;
        Pair target=pair;
        BlockingQueue<JSONObject> queue=new ArrayBlockingQueue<>(1);
        actions=queue;
        new Thread(()->loop(id,target,queue),"phone-link").start();
    }
    private void post(long id,Runnable r){runOnUiThread(()->{if(generation==id)r.run();});}
    private void loop(long id,Pair target,BlockingQueue<JSONObject> queue){
        boolean paired=false;
        while(id==generation){
            try(Tunnel t=new Tunnel()){
                live=t;
                if(id!=generation)return;
                t.open(target);
                JSONObject hello=t.exchange(msg("hello","invite",paired?"":target.invite,"token",target.token));
                if(hello.optBoolean("denied")){
                    post(id,()->status("ACCESS DENIED   /   PAIR AGAIN",false));return;
                }
                if(hello.optBoolean("pending")){
                    post(id,()->{status("○  WAITING FOR CONFIRMATION",false);waiting(target);});
                }else if(hello.optBoolean("paired")){
                    paired=true;
                    post(id,()->{ previous="";status("●  CONNECTED",true); });
                    while(id==generation){
                        String current=selected;
                        JSONObject action=queue.poll(1000,TimeUnit.MILLISECONDS);
                        if(id!=generation)return;
                        JSONObject request=action==null?msg("state","page",current,"incremental",true):action;
                        JSONObject answer=t.exchange(request);
                        post(id,()->{
                            if(action!=null)busy=false;
                            if(action!=null || selected.equals(current))display(request,answer);
                        });
                    }
                }
            }catch(Exception e){
                post(id,()->{
                    if(busy){busy=false;actions.clear();toast("Check the chat before retrying. Delivery uncertain.");}
                    status("○  RECONNECTING TO LAPTOP",false);
                });
            }
            try{Thread.sleep(2300);}catch(InterruptedException e){return;}
        }
    }

    private void display(JSONObject req,JSONObject data) {
        if(data.optBoolean("unchanged"))return;
        if(data.has("error")){
            if(!req.optString("op").equals("state"))toast(data.optString("error"));
            else if(page==2){status("CHAT CLOSED   /   GO BACK",false);}
            return;
        }
        if(data.has("file")){
            download=android.util.Base64.decode(data.optString("file"),2);
            startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                .setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE,data.optString("name")),2);return;
        }
        if(data.has("open")){
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
            selected=data.optString("open");page=2;reset("CODEX");
            composer=ui.input("Ask Codex anything");
            ui.add(controls,composer);phase="";buttons();return;
        }
        if(data.optBoolean("accepted")){
            if(req.optString("op").equals("send")||req.optString("op").equals("steer")||req.optString("op").equals("queue")){
                composer.setText("");fileName="";payload="";buttons();
            }
            return;
        }
        String fingerprint=data.toString();
        if(previous.equals(fingerprint))return;
        boolean bottom=previous.isEmpty() || body.getHeight()-scroll.getScrollY()-scroll.getHeight()<ui.d(70);
        previous=fingerprint;
        int offset=scroll.getScrollY();
        body.removeAllViews();
        if(page==1){
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
            banner("CHATS");
            JSONArray chats=data.optJSONArray("chats");
            if(chats==null)return;
            if(chats.length()==0)ui.add(body,ui.label("Start a task on this laptop.",15,MUTE));
            for(int i=0;i<chats.length();i++){
                JSONObject row=chats.optJSONObject(i);
                TextView item=ui.key(row.optString("name"),false,()->command(msg("open","id",row.optString("id"))));
                item.setGravity(Gravity.START|Gravity.CENTER_VERTICAL);
                item.setMaxLines(2);item.setTextColor(INK);
                String badge=row.optString("badge");
                if(!badge.isEmpty())ui.add(body,ui.label("●  "+badge,12,ALERT));
                ui.add(body,item);
            }
            scroll.post(()->scroll.scrollTo(0,offset));
            return;
        }
        title.setText(data.optString("name","Codex"));
        String next=data.optString("phase");
        turn=data.optString("turn");
        if(!next.equals(phase)){phase=next;buttons();}
        status("●  "+phase+(data.optBoolean("queued")?"  + QUEUED":"")+"   /   "+data.optString("model","DEFAULT"),true);
        JSONArray rows=data.optJSONArray("messages");
        for(int i=0;rows!=null && i<rows.length();i++){
            JSONObject row=rows.optJSONObject(i);
            boolean mine=row.optBoolean("user");
            TextView t=ui.label(row.optString("text"),16,INK);
            t.setTypeface(Typeface.MONOSPACE);t.setTextIsSelectable(true);t.setLineSpacing(0,1.15f);
            if(mine){t.setBackground(ui.new Plate(false,false));ui.pad(t,14,12);}
            else ui.add(body,ui.label("CODEX",13,GREEN));
            ui.add(body,t);
            if(mine)((LinearLayout.LayoutParams)t.getLayoutParams()).leftMargin=ui.d(28);
        }
        JSONArray files=data.optJSONArray("files");
        for(int i=0;files!=null && i<files.length();i++){
            JSONObject file=files.optJSONObject(i);
            ui.add(body,ui.key("↓   "+file.optString("name"),false,()->command(msg("download","page",selected,"file",file.optString("id")))));
        }
        JSONObject review=data.optJSONObject("review");
        if(review!=null){
            ui.add(body,ui.label(review.optString("title"),15,ALERT));
            TextView detail=ui.label(review.optString("detail"),14,INK);
            detail.setTextIsSelectable(true);ui.add(body,detail);
            LinearLayout options=ui.box(true);
            for(boolean yes:new boolean[]{false,true}){
                String name=yes?(review.optBoolean("late")?"RETRY":"APPROVE"):"DECLINE";
                ui.fill(options,ui.key(name,false,()->confirm(name+" this exact request?",()->command(msg("review","page",selected,"ref",review.optString("ref"),"yes",yes)))));
            }
            ui.add(body,options);
        }
        JSONObject question=data.optJSONObject("question");
        if(question!=null)ui.add(body,ui.key("ANSWER QUESTION   ›",true,()->ask(question)));
        scroll.post(()->scroll.scrollTo(0,bottom?body.getHeight():offset));
    }

    private void ask(JSONObject q){
        LinearLayout form=ui.box(false);ui.pad(form,15,12);
        JSONArray fields=q.optJSONArray("fields");
        EditText[] entries=new EditText[fields.length()];
        for(int i=0;i<fields.length();i++){
            JSONObject field=fields.optJSONObject(i);
            ui.add(form,ui.label(field.optString("text"),15,INK));
            EditText input=ui.input("Your answer");entries[i]=input;
            JSONArray choices=field.optJSONArray("options");
            for(int j=0;j<choices.length();j++){
                String choice=choices.optString(j);
                ui.add(form,ui.key(choice,false,()->input.setText(choice)));
            }
            ui.add(form,input);
        }
        ScrollView s=new ScrollView(this);s.addView(form);s.setBackgroundColor(PAPER);
        AlertDialog dlg=new AlertDialog.Builder(this).setView(s).setNegativeButton("Cancel",null).setPositiveButton("Answer",null).create();
        dlg.show();
        dlg.getButton(DialogInterface.BUTTON_POSITIVE).setOnClickListener(v->{
            JSONArray answers=new JSONArray();
            for(EditText t:entries){
                if(t.getText().toString().trim().isEmpty()){t.setError("Answer required");return;}
                answers.put(t.getText().toString());
            }
            command(msg("answer","page",selected,"ref",q.optString("ref"),"answers",answers));dlg.dismiss();
        });
    }

    private void buttons(){
        if(composer==null)return;
        controls.removeViews(1,controls.getChildCount()-1);
        if(!fileName.isEmpty())ui.add(controls,ui.key(fileName+"   ×",false,()->{fileName="";payload="";buttons();}));
        LinearLayout row=ui.box(true);
        row.addView(ui.key("+",false,()->startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"),1)));
        if("RUNNING".equals(phase)){
            ui.fill(row,ui.key("STEER",true,()->submit("steer")));
            ui.fill(row,ui.key("QUEUE",false,()->submit("queue")));
            ui.fill(row,ui.key("STOP",false,()->command(msg("stop","page",selected,"turn",turn))));
        }else{
            ui.fill(row,ui.key("PLAN",false,()->submit("plan")));
            ui.fill(row,ui.key("SEND  ›",true,()->submit("send")));
        }
        controls.addView(row);
    }
    private void submit(String op){
        String text=composer.getText().toString();
        if(text.trim().isEmpty()&&payload.isEmpty())return;
        command(msg(op.equals("plan")?"send":op,"page",selected,"turn",turn,"text",text,"plan",op.equals("plan"),"name",fileName,"data",payload));
    }
    @Override public void onActivityResult(int request,int result,Intent intent){
        super.onActivityResult(request,result,intent);
        if(result!=RESULT_OK || intent==null || intent.getData()==null){download=null;return;}
        Uri uri=intent.getData();
        if(!"content".equals(uri.getScheme()))return;
        try{
            if(request==2 && download!=null){
                try(OutputStream out=getContentResolver().openOutputStream(uri)){out.write(download);}
                download=null;toast("File saved");return;
            }
            if(request!=1 || composer==null)return;
            String name="attachment";
            try(android.database.Cursor c=getContentResolver().query(uri,new String[]{"_display_name"},null,null,null)){
                if(c!=null && c.moveToFirst() && !c.isNull(0))name=c.getString(0);
            }
            try(InputStream in=getContentResolver().openInputStream(uri);ByteArrayOutputStream data=new ByteArrayOutputStream()){
                byte[] buf=new byte[32768];int n;
                while((n=in.read(buf))>0){
                    if(data.size()+n>6*1024*1024){toast("Choose a file up to 6 MiB");return;}
                    data.write(buf,0,n);
                }
                if(data.size()==0){toast("Choose a nonempty file");return;}
                payload=android.util.Base64.encodeToString(data.toByteArray(),2);
                fileName=name;buttons();
            }
        }catch(Exception e){toast("Cannot transfer this file");}
    }
}
