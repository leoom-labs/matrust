% read_messages.m: voltage and temperature from the rover's messages
messages = readlines('messages.txt');

found = regexp(messages, 'battery ([\d.]+)', 'tokens', 'once');
volts = str2double([found{:}]');
found = regexp(messages, 'motor ([\d.]+)', 'tokens', 'once');
celsius = str2double([found{:}]');

news = sprintf('Battery %.1f V, motor %.1f C', volts(end), celsius(end));
disp(news)
