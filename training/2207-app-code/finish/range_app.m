function range_app
% range_app: how far does the rover still get after a drive?
fig = uifigure('Name', 'Range calculator');
layout = uigridlayout(fig, [2 2]);
layout.RowHeight = {40, '1x'};

button = uibutton(layout, 'Text', 'Load a drive');
answer = uilabel(layout, 'Text', 'No drive yet', 'FontSize', 20);
ax = uiaxes(layout);
ax.Layout.Row = 2;
ax.Layout.Column = [1 2];

button.ButtonPushedFcn = @(src, event) calculate(ax, answer);
end

function calculate(ax, answer)
[file, folder] = uigetfile('*.mat');
if isequal(file, 0), return, end
d = load(fullfile(folder, file));
km = range_left(d.time, d.voltage, d.current, d.speed);
answer.Text = sprintf('%.1f km left', km);
dt = d.time(2) - d.time(1);                                  % seconds
way = cumsum(d.speed) * dt / 1000;                           % km
energy = 240 - cumsum(d.voltage .* d.current) * dt / 3600;   % Wh
plot(ax, way, energy, 'LineWidth', 2)
hold(ax, 'on')
plot(ax, [way(end), way(end) + km], [energy(end), 0], '--', 'LineWidth', 2)
hold(ax, 'off')
xlabel(ax, 'Distance (km)')
ylabel(ax, 'Energy left (Wh)')
end
