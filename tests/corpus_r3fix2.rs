use matrust::Engine;

#[test]
fn nested_cell_growth_evaluates_outer_indices_once() {
    let mut e = Engine::default();
    e.execute(
        "global k; k=1; C={0}; C{bump()}(1)=7;
         assert(k==2 && numel(C)==2 && C{2}==7);
         k=1; C={0}; C{bump()}.x=7;
         assert(k==2 && numel(C)==2 && C{2}.x==7);
         k=1; C={0}; C{bump()}{2}=7;
         assert(k==2 && numel(C)==2 && C{2}{2}==7);
         k=1; C={0}; C{bump(),bump()}(1)=7;
         assert(k==3 && isequal(size(C),[2 3]) && C{2,3}==7);
         k=0; C={0}; C{bump()}(1)=7;
         assert(k==1 && C{1}==7);
         function j=bump(), global k; k=k+1; j=k; end",
    )
    .unwrap();
}

#[test]
fn figure_replacechildren_switches_to_add_after_plot() {
    let mut e = Engine::default();
    e.execute(
        "f=figure('Visible','off'); set(f,'NextPlot','replacechildren');
         plot(1:2); assert(strcmp(get(f,'NextPlot'),'add'));
         ax=gca; hold on; plot(2:3);
         assert(isequal(gca,ax) && strcmp(get(ax,'NextPlot'),'add') && numel(get(ax,'Children'))==2);
         hold off; set(ax,'NextPlot','replacechildren'); plot(3:4);
         assert(strcmp(get(ax,'NextPlot'),'replacechildren') && numel(get(ax,'Children'))==1);",
    ).unwrap();
}
