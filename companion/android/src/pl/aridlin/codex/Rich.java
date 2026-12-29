package pl.aridlin.codex;

import android.content.*;
import android.graphics.*;
import android.text.*;
import android.text.style.*;
import android.view.Gravity;
import android.widget.*;
import java.util.regex.*;
import static pl.aridlin.codex.Press.*;

/** A bounded, native renderer. Never execute markup or resolve URLs. */
final class Rich {
    private static final Pattern START=Pattern.compile("(?m)^ {0,3}(`{3,}|~{3,})([^\\r\\n]*)\\r?\\n");
    private static final Pattern INLINE=Pattern.compile("(?m)^#{1,4} +([^\\n]+)|\\*\\*([^*\\n]+)\\*\\*|`([^`\\n]+)`|\\[([^\\]\\n]{1,160})\\]\\(([^()/:\\n]{1,255})\\)");
    static void reply(Press ui,LinearLayout parent,String text){
        reply(ui,parent,text,java.util.Collections.emptyMap());
    }
    static void reply(Press ui,LinearLayout parent,String text,java.util.Map<String,Runnable> previews){
        int at=0;
        Matcher start=START.matcher(text);
        for(int n=0;n<16 && start.find(at);n++){
            prose(ui,parent,text.substring(at,start.start()),previews);
            String marker=start.group(1),info=start.group(2).trim();
            Pattern close=Pattern.compile("(?m)^ {0,3}"+marker.charAt(0)+"{"+marker.length()+",}[ \\t]*\\r?$");
            Matcher end=close.matcher(text);
            int first=start.end();
            boolean complete=end.find(first);
            String body=text.substring(first,complete?end.start():text.length());
            if(complete && body.endsWith("\n"))body=body.substring(0,body.length()-1);
            String language=info.split("\\s+",2)[0];
            code(ui,parent,language,body);
            at=complete?end.end():text.length();
        }
        prose(ui,parent,text.substring(at),previews);
    }
    private static void prose(Press ui,LinearLayout parent,String raw,java.util.Map<String,Runnable> previews){
        String text=raw.trim();
        if(text.isEmpty())return;
        SpannableStringBuilder out=new SpannableStringBuilder();
        Matcher m=INLINE.matcher(text);
        int at=0;
        while(m.find()){
            out.append(text,at,m.start());
            if(m.group(4)!=null){
                // Only names mapped to a single available file on this page. Never open a URL.
                Runnable action=previews.get(m.group(5));
                if(action==null)out.append(m.group());
                else{
                    int from=out.length();
                    out.append(m.group(4));
                    out.setSpan(new ClickableSpan(){
                        public void onClick(android.view.View v){action.run();}
                    },from,out.length(),Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                }
                at=m.end();
                continue;
            }
            int group=m.group(1)!=null?1:m.group(2)!=null?2:3;
            int first=out.length();
            out.append(m.group(group));
            if(group<3)out.setSpan(new StyleSpan(Typeface.BOLD),first,out.length(),33);
            if(group==1)out.setSpan(new RelativeSizeSpan(1.13f),first,out.length(),33);
            if(group!=2)out.setSpan(new ForegroundColorSpan(GREEN),first,out.length(),33);
            at=m.end();
        }
        out.append(text,at,text.length());
        TextView t=ui.label("",16,INK);
        t.setTypeface(Typeface.MONOSPACE);t.setTextIsSelectable(true);
        t.setLineSpacing(0,1.15f);t.setText(out);
        if(out.getSpans(0,out.length(),ClickableSpan.class).length>0){
            t.setLinkTextColor(GREEN);
            t.setMovementMethod(android.text.method.LinkMovementMethod.getInstance());
        }
        ui.add(parent,t);
    }
    static void code(Press ui,LinearLayout parent,String language,String source){
        LinearLayout box=ui.box(false),head=ui.box(true);
        box.setBackground(ui.new Plate(false,false));ui.pad(box,9,5);
        String tag=language.matches("[a-zA-Z0-9_+#.-]{1,14}")?language.toUpperCase(java.util.Locale.ROOT):"CODE";
        TextView title=ui.label(tag,13,GREEN);
        title.setSingleLine(true);title.setEllipsize(TextUtils.TruncateAt.END);
        ui.fill(head,title);
        TextView content=ui.label(source,14,INK);
        content.setTypeface(Typeface.MONOSPACE);content.setTextIsSelectable(true);
        content.setLineSpacing(0,1.15f);content.setGravity(Gravity.START);
        LinearLayout frame=ui.box(false);
        TextView wrap=ui.key("WRAP",false,()->{});
        wrap.setOnClickListener(v->{
            boolean wrapped=content.getParent()==frame;
            ((android.view.ViewGroup)content.getParent()).removeView(content);
            frame.removeAllViews();
            if(wrapped){
                HorizontalScrollView h=new HorizontalScrollView(ui.ctx);
                h.addView(content);frame.addView(h);
            }else frame.addView(content,-1,-2);
            wrap.setText(wrapped?"WRAP":"SCROLL");
        });
        head.addView(wrap);
        ((LinearLayout.LayoutParams)wrap.getLayoutParams()).rightMargin=ui.d(6);
        head.addView(ui.key("COPY",false,()->{
            ui.ctx.getSystemService(android.content.ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("Code",source));
            if(android.os.Build.VERSION.SDK_INT<33)Toast.makeText(ui.ctx,"Code copied",Toast.LENGTH_SHORT).show();
        }));
        HorizontalScrollView h=new HorizontalScrollView(ui.ctx);
        h.addView(content);frame.addView(h);
        ui.add(box,head);ui.add(box,frame);ui.add(parent,box);
    }
}
