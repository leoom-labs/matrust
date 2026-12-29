% A model from commands: step, motor, scope
new_system('small')

add_block('simulink/Sources/Step', 'small/Step', 'Position', [100 100 164 140])
add_block('simulink/Continuous/Transfer Fcn', 'small/Motor', 'Position', [260 100 324 140])
add_block('simulink/Sinks/Scope', 'small/Scope', 'Position', [420 100 484 140])

add_line('small', 'Step/1', 'Motor/1')
add_line('small', 'Motor/1', 'Scope/1')
